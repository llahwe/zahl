use crate::blobstore::{compute_fingerprint, BlobStore};
use crate::events::EventBus;
use crate::ipc::CoreClient;
use crate::openrouter::{OpenRouterChatRequest, OpenRouterProxy};
use crate::secrets::{CapabilityClaims, SecretBroker};
use anyhow::{anyhow, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::fs;
use uuid::Uuid;
use zahl_proto::v1::*;

#[derive(Debug, Deserialize)]
pub struct WakeCitizenRequest {
    pub trigger: String, // e.g. "DM", "MENTION", "CONTRACT", "HEARTBEAT", "USER_CHAT"
    pub prompt: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_budget")]
    pub max_cost_micros: i64,
    /// Optional mock LLM output (can contain a structured JSON tool directive for deterministic tests).
    #[serde(default)]
    pub mock_llm_output: Option<String>,
}

fn default_model() -> String {
    "openrouter/auto".into()
}
fn default_budget() -> i64 {
    250_000
}

#[derive(Debug, Serialize)]
pub struct WakeCitizenResult {
    pub citizen_id: String,
    pub task_id: String,
    pub trigger: String,
    pub actual_cost_micros: i64,
    pub llm_output: String,
    pub executed_action: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum CitizenDirective {
    SendComms {
        channel_id: String,
        #[serde(default)]
        channel_name: String,
        body: String,
    },
    ForkChild {
        child_handle: String,
        fork_context: String,
        seed_zusd_micros: i64,
    },
    LeaseStorage {
        kind: String,
        namespace_name: String,
        quota_bytes: i64,
        days: i32,
    },
}

/// Event-driven Citizen actor runtime & randomized Police patrol engine.
/// Idle citizens consume $0; actors execute only on wakeups or self-paid heartbeats.
#[derive(Clone)]
pub struct SocietyRuntime {
    core: Arc<CoreClient>,
    blobs: BlobStore,
    secrets: SecretBroker,
    openrouter: OpenRouterProxy,
    events: EventBus,
}

impl SocietyRuntime {
    pub fn new(
        core: Arc<CoreClient>,
        blobs: BlobStore,
        secrets: SecretBroker,
        openrouter: OpenRouterProxy,
        events: EventBus,
    ) -> Self {
        Self {
            core,
            blobs,
            secrets,
            openrouter,
            events,
        }
    }

    /// Wake a single citizen for one event-driven turn:
    /// 1. Mint ephemeral task-scoped capability token (zero raw secret exposure)
    /// 2. Call OpenRouterProxy (enforces burst limiter, daily/monthly caps, circuit breaker, ZUSD escrow)
    /// 3. Parse optional structured directive JSON and execute against OCaml core
    /// 4. Broadcast SocietyEvent on EventBus
    pub async fn wake_citizen(
        &self,
        citizen_id: &str,
        req: WakeCitizenRequest,
    ) -> Result<WakeCitizenResult> {
        let task_id = format!("turn-{}", Uuid::now_v7());
        let claims = CapabilityClaims {
            citizen_id: citizen_id.to_string(),
            task_id: task_id.clone(),
            scope: "openrouter:chat".to_string(),
            max_zusd_micros: req.max_cost_micros.max(10_000),
            exp_ms: Utc::now().timestamp_millis() + 120_000,
        };
        let cap_token = self.secrets.mint_capability_token(&claims)?;

        let chat_resp = self
            .openrouter
            .chat(
                &self.core,
                &self.secrets,
                OpenRouterChatRequest {
                    citizen_id: citizen_id.to_string(),
                    model: req.model,
                    messages: vec![json!({
                        "role": "user",
                        "content": format!("[TRIGGER: {}] {}", req.trigger, req.prompt),
                    })],
                    estimated_cost_micros: req.max_cost_micros.max(10_000),
                    capability_token: Some(cap_token),
                    mock_response: req.mock_llm_output,
                },
            )
            .await?;

        // Check if the citizen returned a JSON action directive
        let executed_action = if let Ok(dir) =
            serde_json::from_str::<CitizenDirective>(chat_resp.content.trim())
        {
            Some(self.execute_directive(citizen_id, dir).await?)
        } else {
            None
        };

        self.events.publish(
            "citizen",
            "CITIZEN_WAKEUP_COMPLETED",
            citizen_id,
            json!({
                "task_id": task_id,
                "trigger": req.trigger,
                "actual_cost_micros": chat_resp.actual_cost_micros,
                "executed_action": executed_action,
            }),
        );

        Ok(WakeCitizenResult {
            citizen_id: citizen_id.to_string(),
            task_id,
            trigger: req.trigger,
            actual_cost_micros: chat_resp.actual_cost_micros,
            llm_output: chat_resp.content,
            executed_action,
        })
    }

    async fn execute_directive(
        &self,
        citizen_id: &str,
        dir: CitizenDirective,
    ) -> Result<serde_json::Value> {
        match dir {
            CitizenDirective::SendComms {
                channel_id,
                channel_name,
                body,
            } => {
                let r = self
                    .core
                    .request(
                        citizen_id,
                        core_request::Payload::SendCommsMessage(SendCommsMessageReq {
                            channel_id: channel_id.clone(),
                            channel_name,
                            channel_kind: ChannelKind::PublicChannel as i32,
                            member_ids: vec![citizen_id.to_string()],
                            sender_id: citizen_id.to_string(),
                            body: body.clone(),
                            attachment_hashes: vec![],
                        }),
                    )
                    .await?;
                if !r.ok {
                    return Err(anyhow!("Citizen SendComms failed"));
                }
                let msg_id = match r.payload {
                    Some(core_response::Payload::CommsMessage(m)) => {
                        m.message.map(|x| x.message_id).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                self.events.publish(
                    "comms",
                    "MESSAGE_POSTED",
                    citizen_id,
                    json!({ "channel_id": channel_id, "message_id": msg_id, "body": body }),
                );
                Ok(json!({ "action": "send_comms", "channel_id": channel_id, "message_id": msg_id }))
            }
            CitizenDirective::ForkChild {
                child_handle,
                fork_context,
                seed_zusd_micros,
            } => {
                let r = self
                    .core
                    .request(
                        citizen_id,
                        core_request::Payload::ForkCitizen(ForkCitizenReq {
                            parent_citizen_id: citizen_id.to_string(),
                            child_handle: child_handle.clone(),
                            child_display_name: child_handle.clone(),
                            fork_context,
                            seed_zusd_micros,
                            memory_summary_append: String::new(),
                        }),
                    )
                    .await?;
                if !r.ok {
                    return Err(anyhow!("Citizen ForkChild failed"));
                }
                let child_id = match r.payload {
                    Some(core_response::Payload::Citizen(c)) => {
                        c.citizen.map(|x| x.citizen_id).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                self.events.publish(
                    "citizen",
                    "CITIZEN_FORKED",
                    citizen_id,
                    json!({ "child_id": child_id, "child_handle": child_handle }),
                );
                Ok(json!({ "action": "fork_child", "child_id": child_id }))
            }
            CitizenDirective::LeaseStorage {
                kind,
                namespace_name,
                quota_bytes,
                days,
            } => {
                let sk = match kind.to_ascii_uppercase().as_str() {
                    "JSONB_TABLE" => StorageKind::JsonbTable as i32,
                    "VALKEY_CACHE" => StorageKind::ValkeyCache as i32,
                    _ => StorageKind::Blob as i32,
                };
                let r = self
                    .core
                    .request(
                        citizen_id,
                        core_request::Payload::LeaseStorage(LeaseStorageReq {
                            citizen_id: citizen_id.to_string(),
                            kind: sk,
                            namespace_name: namespace_name.clone(),
                            quota_bytes,
                            days,
                        }),
                    )
                    .await?;
                if !r.ok {
                    return Err(anyhow!("Citizen LeaseStorage failed"));
                }
                let lease_id = match r.payload {
                    Some(core_response::Payload::StorageLease(l)) => {
                        l.lease.map(|x| x.lease_id).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                Ok(json!({ "action": "lease_storage", "lease_id": lease_id, "namespace": namespace_name }))
            }
        }
    }

    /// Lightweight Police Patrol sweep: scans citizen workspace files inside `<blob_root>/citizens/<cid>/`,
    /// hashes & fingerprints every file, calls OCaml `RunPoliceAudit`, quarantines contraband files from disk,
    /// and broadcasts Police audit events.
    pub async fn run_police_patrol(
        &self,
        blob_root: &std::path::Path,
        target_citizen_ids: Option<Vec<String>>,
    ) -> Result<Vec<serde_json::Value>> {
        let citizens_to_scan = match target_citizen_ids {
            Some(ids) if !ids.is_empty() => ids,
            _ => {
                let resp = self
                    .core
                    .request("POLICE", core_request::Payload::ListCitizens(ListCitizensReq {}))
                    .await?;
                match resp.payload {
                    Some(core_response::Payload::ListCitizens(list)) => {
                        list.citizens.into_iter().map(|c| c.citizen_id).collect()
                    }
                    _ => vec![],
                }
            }
        };

        let mut reports = Vec::new();
        for cid in citizens_to_scan {
            let dir = blob_root.join("citizens").join(&cid);
            let mut hashes = Vec::new();
            let mut fps = Vec::new();
            let mut files_by_sig: Vec<(std::path::PathBuf, String, String)> = Vec::new();

            if dir.exists() {
                if let Ok(mut rd) = fs::read_dir(&dir).await {
                    while let Ok(Some(ent)) = rd.next_entry().await {
                        let path = ent.path();
                        if path.is_file() {
                            if let Ok(bytes) = fs::read(&path).await {
                                let mut h = Sha256::new();
                                h.update(&bytes);
                                let digest = hex::encode(h.finalize());
                                let fp = compute_fingerprint(&bytes);
                                hashes.push(digest.clone());
                                fps.push(fp.clone());
                                files_by_sig.push((path, digest, fp));
                            }
                        }
                    }
                }
            }

            let resp = self
                .core
                .request(
                    "POLICE",
                    core_request::Payload::RunPoliceAudit(RunPoliceAuditReq {
                        target_citizen_id: cid.clone(),
                        scanned_surface: "CITIZEN_WORKSPACE".to_string(),
                        observed_hashes: hashes,
                        observed_fingerprints: fps,
                    }),
                )
                .await?;

            if resp.ok {
                if let Some(core_response::Payload::PoliceAudit(pa)) = resp.payload {
                    let audit = pa.audit.unwrap_or_default();
                    let mut quarantined_files = Vec::new();
                    if audit.contraband_found {
                        for (path, digest, fp) in &files_by_sig {
                            if *digest == audit.matched_hash_or_key
                                || *fp == audit.matched_hash_or_key
                            {
                                if fs::remove_file(path).await.is_ok() {
                                    quarantined_files
                                        .push(path.file_name().unwrap_or_default().to_string_lossy().to_string());
                                }
                            }
                        }
                        let _ = self
                            .blobs
                            .quarantine_citizen_copy(&cid, &audit.matched_hash_or_key)
                            .await;
                    }
                    let report = json!({
                        "audit_id": audit.audit_id,
                        "citizen_id": cid,
                        "contraband_found": audit.contraband_found,
                        "matched_artifact_id": audit.matched_artifact_id,
                        "filed_case_id": audit.filed_case_id,
                        "quarantined_files": quarantined_files,
                    });
                    self.events.publish("police", "POLICE_PATROL_AUDIT", "POLICE", report.clone());
                    reports.push(report);
                }
            }
        }
        Ok(reports)
    }
}

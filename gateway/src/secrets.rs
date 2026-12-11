use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::RwLock;

type HmacSha256 = Hmac<Sha256>;

/// Ephemeral, least-privilege capability token minted by zahl-be-gateway for a single agent task.
/// Agents NEVER receive raw 1Password API keys; they present this token to gateway proxies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityClaims {
    pub citizen_id: String,
    pub task_id: String,
    pub scope: String, // e.g. "openrouter:chat", "judge0:exec", "browser:session"
    pub max_zusd_micros: i64,
    pub exp_ms: i64,
}

#[derive(Clone)]
pub struct SecretBroker {
    signing_key: Vec<u8>,
    vault_name: String,
    /// In-memory override / cache (with TTL) so tests & high-frequency calls avoid spawning `op` repeatedly.
    cache: Arc<RwLock<HashMap<String, (String, i64)>>>,
}

impl SecretBroker {
    pub fn new(signing_key: Vec<u8>, vault_name: impl Into<String>) -> Self {
        Self {
            signing_key,
            vault_name: vault_name.into(),
            cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn mint_capability_token(&self, claims: &CapabilityClaims) -> Result<String> {
        let payload_json = serde_json::to_vec(claims)?;
        let payload_b64 = URL_SAFE_NO_PAD.encode(payload_json);
        let mut mac = HmacSha256::new_from_slice(&self.signing_key)
            .map_err(|_| anyhow!("Invalid HMAC signing key"))?;
        mac.update(payload_b64.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        Ok(format!("{payload_b64}.{sig_b64}"))
    }

    pub fn verify_capability_token(&self, token: &str, required_scope: &str) -> Result<CapabilityClaims> {
        let (payload_b64, sig_b64) = token
            .split_once('.')
            .ok_or_else(|| anyhow!("Malformed capability token"))?;
        let mut mac = HmacSha256::new_from_slice(&self.signing_key)
            .map_err(|_| anyhow!("Invalid HMAC signing key"))?;
        mac.update(payload_b64.as_bytes());
        let expected_sig = URL_SAFE_NO_PAD.decode(sig_b64)?;
        mac.verify_slice(&expected_sig)
            .map_err(|_| anyhow!("Invalid capability token signature"))?;

        let payload_bytes = URL_SAFE_NO_PAD.decode(payload_b64)?;
        let claims: CapabilityClaims = serde_json::from_slice(&payload_bytes)?;
        let now_ms = Utc::now().timestamp_millis();
        if claims.exp_ms <= now_ms {
            return Err(anyhow!("Capability token expired"));
        }
        if claims.scope != required_scope && claims.scope != "*" {
            return Err(anyhow!(
                "Capability token scope '{}' does not permit '{}'",
                claims.scope,
                required_scope
            ));
        }
        Ok(claims)
    }

    /// Fetch secret from 1Password Service Account vault (`op://vault/item/field`),
    /// with 5-minute in-memory TTL cache. Never logs or returns raw secret to agent callers.
    pub async fn resolve_op_secret(&self, item: &str, field: &str) -> Result<String> {
        let uri = format!("op://{}/{}/{}", self.vault_name, item, field);
        let now_ms = Utc::now().timestamp_millis();
        {
            let guard = self.cache.read().await;
            if let Some((val, exp)) = guard.get(&uri) {
                if *exp > now_ms {
                    return Ok(val.clone());
                }
            }
        }

        // Allow explicit env override only for local-dev CI without 1Password Service Account
        let env_key = format!(
            "ZAHL_SECRET_{}_{}",
            item.to_ascii_uppercase().replace('-', "_"),
            field.to_ascii_uppercase().replace('-', "_")
        );
        if let Ok(v) = std::env::var(&env_key) {
            if !v.trim().is_empty() {
                self.cache
                    .write()
                    .await
                    .insert(uri, (v.clone(), now_ms + 300_000));
                return Ok(v);
            }
        }

        let output = Command::new("op")
            .args(["read", &uri])
            .output()
            .await
            .map_err(|e| anyhow!("Failed to invoke 1Password CLI `op`: {e}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!("1Password secret lookup failed for {uri}: {stderr}"));
        }
        let secret = String::from_utf8(output.stdout)?.trim().to_string();
        self.cache
            .write()
            .await
            .insert(uri, (secret.clone(), now_ms + 300_000));
        Ok(secret)
    }
}

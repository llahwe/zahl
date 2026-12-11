use crate::ipc::CoreClient;
use crate::secrets::SecretBroker;
use anyhow::{anyhow, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::Mutex;
use zahl_proto::v1::{
    core_request, core_response, ReserveOpenRouterReq, SettleOpenRouterReq,
};

#[derive(Debug, Deserialize)]
pub struct OpenRouterChatRequest {
    pub citizen_id: String,
    pub model: String,
    pub messages: Vec<serde_json::Value>,
    pub estimated_cost_micros: i64,
    #[serde(default)]
    pub capability_token: Option<String>,
    /// Optional dry-run / mock mode for offline testing without hitting external OpenRouter.
    #[serde(default)]
    pub mock_response: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct OpenRouterChatResponse {
    pub reservation_id: String,
    pub actual_cost_micros: i64,
    pub content: String,
}

/// Defense-in-depth OpenRouter proxy:
/// 1. Optional capability-token verification
/// 2. Fast gateway sliding-window burst rate-limiter (Valkey/in-memory)
/// 3. OCaml Central Bank reserve (checks caps + circuit breaker + escrows ZUSD)
/// 4. 1Password Secret Broker resolves OPENROUTER_API_KEY in memory
/// 5. Exact cost settlement via OCaml Central Bank
#[derive(Clone)]
pub struct OpenRouterProxy {
    http: reqwest::Client,
    burst_window_ms: i64,
    burst_max_calls: usize,
    call_history: Arc<Mutex<HashMap<String, VecDeque<i64>>>>,
}

impl OpenRouterProxy {
    pub fn new(burst_window_secs: i64, burst_max_calls: usize) -> Self {
        Self {
            http: reqwest::Client::new(),
            burst_window_ms: burst_window_secs.max(1) * 1000,
            burst_max_calls: burst_max_calls.max(1),
            call_history: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn check_burst_rate(&self, citizen_id: &str) -> Result<()> {
        let now = Utc::now().timestamp_millis();
        let mut guard = self.call_history.lock().await;
        let deque = guard.entry(citizen_id.to_string()).or_default();
        while let Some(&ts) = deque.front() {
            if now - ts > self.burst_window_ms {
                deque.pop_front();
            } else {
                break;
            }
        }
        if deque.len() >= self.burst_max_calls {
            return Err(anyhow!(
                "Gateway burst rate limit exceeded for {citizen_id} ({} calls in {}ms)",
                deque.len(),
                self.burst_window_ms
            ));
        }
        deque.push_back(now);
        Ok(())
    }

    pub async fn chat(
        &self,
        core: &CoreClient,
        secrets: &SecretBroker,
        req: OpenRouterChatRequest,
    ) -> Result<OpenRouterChatResponse> {
        if let Some(ref tok) = req.capability_token {
            let claims = secrets.verify_capability_token(tok, "openrouter:chat")?;
            if claims.citizen_id != req.citizen_id {
                return Err(anyhow!("Capability token citizen mismatch"));
            }
            if req.estimated_cost_micros > claims.max_zusd_micros {
                return Err(anyhow!("Estimated cost exceeds capability token cap"));
            }
        }

        self.check_burst_rate(&req.citizen_id).await?;

        // Reserve ZUSD in OCaml Central Bank (enforces daily/monthly cap & circuit breaker)
        let reserve_resp = core
            .request(
                &req.citizen_id,
                core_request::Payload::ReserveOpenrouter(ReserveOpenRouterReq {
                    citizen_id: req.citizen_id.clone(),
                    estimated_cost_micros: req.estimated_cost_micros,
                    model_id: req.model.clone(),
                }),
            )
            .await?;

        if !reserve_resp.ok {
            let err_msg = reserve_resp
                .error
                .map(|e| e.message)
                .unwrap_or_else(|| "OpenRouter reserve denied".into());
            return Err(anyhow!(err_msg));
        }

        let reservation_id = match reserve_resp.payload {
            Some(core_response::Payload::OpenrouterReserve(r)) => r.reservation_id,
            _ => return Err(anyhow!("Unexpected CoreResponse for ReserveOpenRouter")),
        };

        // Execute upstream OpenRouter call (or local mock for deterministic offline tests)
        let (content, actual_cost_micros) = if let Some(mock) = req.mock_response {
            let simulated_cost = (req.estimated_cost_micros / 2).max(1);
            (mock, simulated_cost)
        } else {
            let api_key = secrets.resolve_op_secret("OpenRouter", "api_key").await?;
            let upstream = self
                .http
                .post("https://openrouter.ai/api/v1/chat/completions")
                .bearer_auth(api_key)
                .header("HTTP-Referer", "https://zahl.ai")
                .header("X-Title", "Zahl Agent Society")
                .json(&serde_json::json!({
                    "model": req.model,
                    "messages": req.messages,
                }))
                .send()
                .await?;
            if !upstream.status().is_success() {
                // Refund full reservation on upstream HTTP failure
                let _ = core
                    .request(
                        "SYSTEM",
                        core_request::Payload::SettleOpenrouter(SettleOpenRouterReq {
                            reservation_id: reservation_id.clone(),
                            actual_cost_micros: 0,
                        }),
                    )
                    .await;
                return Err(anyhow!("OpenRouter upstream HTTP {}", upstream.status()));
            }
            let body: serde_json::Value = upstream.json().await?;
            let text = body["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or("")
                .to_string();
            let cost_usd = body["usage"]["cost"].as_f64().unwrap_or(0.0);
            let cost_micros = if cost_usd > 0.0 {
                (cost_usd * 1_000_000.0).ceil() as i64
            } else {
                req.estimated_cost_micros.min(10_000)
            };
            (text, cost_micros)
        };

        // Settle exact OpenRouter spend in OCaml Central Bank
        let settle_resp = core
            .request(
                "SYSTEM",
                core_request::Payload::SettleOpenrouter(SettleOpenRouterReq {
                    reservation_id: reservation_id.clone(),
                    actual_cost_micros,
                }),
            )
            .await?;
        if !settle_resp.ok {
            return Err(anyhow!("Failed to settle OpenRouter spend in Central Bank"));
        }

        Ok(OpenRouterChatResponse {
            reservation_id,
            actual_cost_micros,
            content,
        })
    }
}

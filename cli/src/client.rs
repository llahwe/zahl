use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// HTTP client connecting `zahl` CLI/TUI to `zahl-be-gateway` over Tailscale VPN (or local-dev).
#[derive(Clone)]
pub struct ZahlClient {
    base_url: String,
    bearer_token: String,
    http: reqwest::Client,
}

impl ZahlClient {
    pub fn new(base_url: impl Into<String>, bearer_token: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            bearer_token: bearer_token.into(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn apply_auth(&self, req: reqwest::RequestBuilder, actor: &str) -> reqwest::RequestBuilder {
        let req = req.header("x-zahl-actor", actor);
        if self.bearer_token.is_empty() {
            req
        } else {
            req.bearer_auth(&self.bearer_token)
        }
    }

    pub async fn health(&self) -> Result<Value> {
        let resp = self.http.get(format!("{}/health", self.base_url)).send().await?;
        Ok(resp.json().await?)
    }

    pub async fn list_citizens(&self) -> Result<Vec<Value>> {
        let v: Value = self
            .apply_auth(
                self.http.get(format!("{}/api/v1/citizens", self.base_url)),
                "SUPERADMIN",
            )
            .send()
            .await?
            .json()
            .await?;
        Ok(v["citizens"].as_array().cloned().unwrap_or_default())
    }

    pub async fn create_citizen(
        &self,
        handle: &str,
        display_name: &str,
        group_id: &str,
        system_prompt: &str,
        initial_zusd_micros: i64,
    ) -> Result<Value> {
        let resp = self
            .apply_auth(
                self.http.post(format!("{}/api/v1/citizens", self.base_url)),
                "SUPERADMIN",
            )
            .json(&json!({
                "handle": handle,
                "display_name": display_name,
                "group_id": group_id,
                "system_prompt": system_prompt,
                "initial_zusd_micros": initial_zusd_micros,
            }))
            .send()
            .await?;
        Ok(resp.json().await?)
    }

    pub async fn fork_citizen(
        &self,
        parent_id: &str,
        child_handle: &str,
        fork_context: &str,
        seed_zusd_micros: i64,
    ) -> Result<Value> {
        let resp = self
            .apply_auth(
                self.http
                    .post(format!("{}/api/v1/citizens/{parent_id}/fork", self.base_url)),
                parent_id,
            )
            .json(&json!({
                "child_handle": child_handle,
                "fork_context": fork_context,
                "seed_zusd_micros": seed_zusd_micros,
            }))
            .send()
            .await?;
        Ok(resp.json().await?)
    }

    pub async fn get_balance(&self, account_id: &str, currency: &str) -> Result<Value> {
        let resp = self
            .apply_auth(
                self.http.get(format!(
                    "{}/api/v1/bank/balance/{account_id}?currency={currency}",
                    self.base_url
                )),
                "SUPERADMIN",
            )
            .send()
            .await?;
        Ok(resp.json().await?)
    }

    pub async fn list_ledger(&self, limit: i32) -> Result<Vec<Value>> {
        let v: Value = self
            .apply_auth(
                self.http
                    .get(format!("{}/api/v1/bank/ledger?limit={limit}", self.base_url)),
                "SUPERADMIN",
            )
            .send()
            .await?
            .json()
            .await?;
        Ok(v["txs"].as_array().cloned().unwrap_or_default())
    }

    pub async fn list_court_cases(&self, only_pending_hitl: bool) -> Result<Vec<Value>> {
        let v: Value = self
            .apply_auth(
                self.http.get(format!(
                    "{}/api/v1/court/cases?only_pending_hitl={only_pending_hitl}",
                    self.base_url
                )),
                "SUPERADMIN",
            )
            .send()
            .await?
            .json()
            .await?;
        Ok(v["cases"].as_array().cloned().unwrap_or_default())
    }

    pub async fn hitl_override(
        &self,
        case_id: &str,
        ruling: &str,
        fine_or_award_micros: i64,
        rationale: &str,
    ) -> Result<Value> {
        let resp = self
            .apply_auth(
                self.http.post(format!(
                    "{}/api/v1/court/cases/{case_id}/hitl-override",
                    self.base_url
                )),
                "SUPERADMIN",
            )
            .json(&json!({
                "ruling": ruling,
                "fine_or_award_micros": fine_or_award_micros,
                "rationale": rationale,
            }))
            .send()
            .await?;
        Ok(resp.json().await?)
    }

    pub async fn run_police_patrol(&self) -> Result<Value> {
        let resp = self
            .apply_auth(
                self.http
                    .post(format!("{}/api/v1/police/patrol", self.base_url)),
                "POLICE",
            )
            .json(&json!({}))
            .send()
            .await?;
        Ok(resp.json().await?)
    }

    pub async fn list_browser_sessions(&self) -> Result<Vec<Value>> {
        let v: Value = self
            .apply_auth(
                self.http
                    .get(format!("{}/api/v1/browser/sessions", self.base_url)),
                "SUPERADMIN",
            )
            .send()
            .await?
            .json()
            .await?;
        Ok(v["sessions"].as_array().cloned().unwrap_or_default())
    }

    pub async fn mcp_forward(&self, raw_json_rpc: Value) -> Result<Value> {
        let resp = self
            .apply_auth(
                self.http.post(format!("{}/mcp", self.base_url)),
                "SUPERADMIN",
            )
            .json(&raw_json_rpc)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!("MCP upstream returned HTTP {}", resp.status()));
        }
        Ok(resp.json().await?)
    }
}

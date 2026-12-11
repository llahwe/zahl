use crate::api::AppState;
use crate::runtime::WakeCitizenRequest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zahl_proto::v1::*;

/// Streamable HTTP JSON-RPC 2.0 Model Context Protocol (MCP) server (`POST /mcp`).
#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    #[allow(dead_code)]
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

fn ok_rpc(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: Some(result),
        error: None,
    }
}

fn err_rpc(id: Value, code: i32, message: impl Into<String>) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(json!({ "code": code, "message": message.into() })),
    }
}

pub async fn handle_mcp(st: &AppState, actor_id: &str, req: JsonRpcRequest) -> JsonRpcResponse {
    let id = req.id.unwrap_or(Value::Null);
    match req.method.as_str() {
        "initialize" => ok_rpc(
            id,
            json!({
                "protocolVersion": "2025-03-26",
                "serverInfo": {
                    "name": "zahl-be-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false }
                }
            }),
        ),
        "tools/list" => ok_rpc(
            id,
            json!({
                "tools": [
                    { "name": "zahl_ping", "description": "Check Zahl OCaml core & gateway health", "inputSchema": { "type": "object", "properties": {} } },
                    { "name": "zahl_list_citizens", "description": "List all citizens in the Zahl society", "inputSchema": { "type": "object", "properties": {} } },
                    { "name": "zahl_create_citizen", "description": "Provision a new genesis citizen with ZUSD seed", "inputSchema": { "type": "object", "required": ["handle"], "properties": { "handle": { "type": "string" }, "display_name": { "type": "string" }, "initial_zusd_micros": { "type": "integer" } } } },
                    { "name": "zahl_get_balance", "description": "Get account balance & circuit breaker status", "inputSchema": { "type": "object", "required": ["account_id"], "properties": { "account_id": { "type": "string" }, "currency": { "type": "string" } } } },
                    { "name": "zahl_list_ledger", "description": "Inspect recent immutable double-entry ledger transactions", "inputSchema": { "type": "object", "properties": { "limit": { "type": "integer" } } } },
                    { "name": "zahl_list_court_cases", "description": "List Court docket and HitL escalations", "inputSchema": { "type": "object", "properties": { "only_pending_hitl": { "type": "boolean" } } } },
                    { "name": "zahl_wake_citizen", "description": "Trigger an event-driven turn for a citizen", "inputSchema": { "type": "object", "required": ["citizen_id", "prompt"], "properties": { "citizen_id": { "type": "string" }, "trigger": { "type": "string" }, "prompt": { "type": "string" }, "mock_llm_output": { "type": "string" } } } },
                    { "name": "zahl_browser_open", "description": "Open an isolated Headless Chrome session for a citizen", "inputSchema": { "type": "object", "required": ["citizen_id", "url"], "properties": { "citizen_id": { "type": "string" }, "url": { "type": "string" } } } },
                    { "name": "zahl_browser_list", "description": "List active backend Chrome sessions", "inputSchema": { "type": "object", "properties": {} } }
                ]
            }),
        ),
        "tools/call" => {
            let tool_name = req.params["name"].as_str().unwrap_or("");
            let args = &req.params["arguments"];
            match dispatch_tool(st, actor_id, tool_name, args).await {
                Ok(val) => ok_rpc(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&val).unwrap_or_default() }],
                        "structuredContent": val
                    }),
                ),
                Err(msg) => err_rpc(id, -32000, msg),
            }
        }
        "resources/list" => ok_rpc(
            id,
            json!({
                "resources": [
                    { "uri": "zahl://society/citizens", "name": "Citizens Registry", "mimeType": "application/json" },
                    { "uri": "zahl://bank/ledger", "name": "Central Bank Ledger", "mimeType": "application/json" },
                    { "uri": "zahl://court/docket", "name": "3-Tier Court Docket", "mimeType": "application/json" }
                ]
            }),
        ),
        other => err_rpc(id, -32601, format!("Unknown MCP method: {other}")),
    }
}

async fn dispatch_tool(
    st: &AppState,
    actor_id: &str,
    tool_name: &str,
    args: &Value,
) -> Result<Value, String> {
    match tool_name {
        "zahl_ping" => {
            let r = st
                .core
                .request(actor_id, core_request::Payload::Ping(PingReq {}))
                .await
                .map_err(|e| e.to_string())?;
            match r.payload {
                Some(core_response::Payload::Ping(p)) => Ok(json!({
                    "core_version": p.core_version,
                    "citizen_count": p.citizen_count,
                    "ledger_tx_count": p.ledger_tx_count,
                })),
                _ => Err("Unexpected Ping response".into()),
            }
        }
        "zahl_list_citizens" => {
            let r = st
                .core
                .request(actor_id, core_request::Payload::ListCitizens(ListCitizensReq {}))
                .await
                .map_err(|e| e.to_string())?;
            match r.payload {
                Some(core_response::Payload::ListCitizens(l)) => Ok(json!({
                    "citizens": l.citizens.into_iter().map(|c| json!({
                        "citizen_id": c.citizen_id,
                        "handle": c.handle,
                        "display_name": c.display_name,
                        "group_id": c.group_id,
                    })).collect::<Vec<_>>()
                })),
                _ => Err("Unexpected ListCitizens response".into()),
            }
        }
        "zahl_create_citizen" => {
            let handle = args["handle"].as_str().ok_or("handle is required")?.to_string();
            let display_name = args["display_name"].as_str().unwrap_or(&handle).to_string();
            let initial = args["initial_zusd_micros"].as_i64().unwrap_or(0);
            let r = st
                .core
                .request(
                    actor_id,
                    core_request::Payload::CreateCitizen(CreateCitizenReq {
                        handle,
                        display_name,
                        group_id: "default".into(),
                        soul: Some(CitizenSoul {
                            system_prompt: args["system_prompt"].as_str().unwrap_or("").into(),
                            bio: args["bio"].as_str().unwrap_or("").into(),
                            specializations: vec![],
                            default_model: "openrouter/auto".into(),
                            heartbeat_enabled: false,
                            heartbeat_interval_secs: 0,
                            allowed_tools: vec![],
                        }),
                        initial_zusd_micros: initial,
                    }),
                )
                .await
                .map_err(|e| e.to_string())?;
            if !r.ok {
                return Err(r.error.map(|e| e.message).unwrap_or_else(|| "Failed".into()));
            }
            match r.payload {
                Some(core_response::Payload::Citizen(c)) => {
                    let cit = c.citizen.unwrap_or_default();
                    Ok(json!({ "citizen_id": cit.citizen_id, "handle": cit.handle }))
                }
                _ => Err("Unexpected CreateCitizen response".into()),
            }
        }
        "zahl_get_balance" => {
            let account_id = args["account_id"]
                .as_str()
                .ok_or("account_id is required")?
                .to_string();
            let currency = args["currency"].as_str().unwrap_or("ZUSD").to_string();
            let r = st
                .core
                .request(
                    actor_id,
                    core_request::Payload::GetBalance(GetBalanceReq {
                        account_id,
                        currency,
                    }),
                )
                .await
                .map_err(|e| e.to_string())?;
            match r.payload {
                Some(core_response::Payload::Balance(b)) => {
                    let bal = b.balance.unwrap_or_default();
                    let br = b.breaker.unwrap_or_default();
                    Ok(json!({
                        "account_id": b.account_id,
                        "currency": bal.currency,
                        "amount_micros": bal.amount_micros,
                        "circuit_breaker_open": br.status == CircuitBreakerStatus::Open as i32,
                    }))
                }
                _ => Err("Unexpected GetBalance response".into()),
            }
        }
        "zahl_list_ledger" => {
            let limit = args["limit"].as_i64().unwrap_or(20) as i32;
            let r = st
                .core
                .request(actor_id, core_request::Payload::ListLedger(ListLedgerReq { limit }))
                .await
                .map_err(|e| e.to_string())?;
            match r.payload {
                Some(core_response::Payload::ListLedger(l)) => Ok(json!({
                    "count": l.txs.len(),
                    "txs": l.txs.into_iter().map(|t| json!({
                        "tx_id": t.tx_id,
                        "kind": t.kind,
                        "memo": t.memo,
                    })).collect::<Vec<_>>()
                })),
                _ => Err("Unexpected ListLedger response".into()),
            }
        }
        "zahl_list_court_cases" => {
            let only_hitl = args["only_pending_hitl"].as_bool().unwrap_or(false);
            let r = st
                .core
                .request(
                    actor_id,
                    core_request::Payload::ListCourtCases(ListCourtCasesReq {
                        only_pending_hitl: only_hitl,
                    }),
                )
                .await
                .map_err(|e| e.to_string())?;
            match r.payload {
                Some(core_response::Payload::ListCourtCases(l)) => Ok(json!({
                    "cases": l.cases.into_iter().map(|c| json!({
                        "case_id": c.case_id,
                        "kind": c.kind,
                        "tier": c.tier,
                        "status": c.status,
                    })).collect::<Vec<_>>()
                })),
                _ => Err("Unexpected ListCourtCases response".into()),
            }
        }
        "zahl_wake_citizen" => {
            let cid = args["citizen_id"]
                .as_str()
                .ok_or("citizen_id is required")?;
            let prompt = args["prompt"].as_str().ok_or("prompt is required")?.to_string();
            let trigger = args["trigger"].as_str().unwrap_or("MCP").to_string();
            let mock_llm_output = args["mock_llm_output"].as_str().map(|s| s.to_string());
            let res = st
                .runtime
                .wake_citizen(
                    cid,
                    WakeCitizenRequest {
                        trigger,
                        prompt,
                        model: "openrouter/auto".into(),
                        max_cost_micros: 250_000,
                        mock_llm_output,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "zahl_browser_open" => {
            let cid = args["citizen_id"]
                .as_str()
                .ok_or("citizen_id is required")?;
            let url = args["url"].as_str().unwrap_or("https://example.com");
            let info = st
                .browser
                .create_session(cid, url, 1280, 720)
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_value(info).map_err(|e| e.to_string())
        }
        "zahl_browser_list" => {
            let list = st.browser.list_sessions().await;
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        unknown => Err(format!("Unknown MCP tool: {unknown}")),
    }
}

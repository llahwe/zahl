use crate::blobstore::BlobStore;
use crate::browser::{BrowserInputEvent, BrowserManager};
use crate::events::EventBus;
use crate::ipc::CoreClient;
use crate::judge0::Judge0Client;
use crate::mcp::{handle_mcp, JsonRpcRequest};
use crate::openrouter::{OpenRouterChatRequest, OpenRouterProxy};
use crate::runtime::{SocietyRuntime, WakeCitizenRequest};
use crate::secrets::{CapabilityClaims, SecretBroker};
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::convert::Infallible;
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use zahl_proto::v1::*;

#[derive(Clone)]
pub struct AppState {
    pub core: Arc<CoreClient>,
    pub blobs: BlobStore,
    pub secrets: SecretBroker,
    pub openrouter: OpenRouterProxy,
    pub judge0: Judge0Client,
    pub events: EventBus,
    pub runtime: SocietyRuntime,
    pub browser: BrowserManager,
    pub bearer_token: String,
}

fn check_auth(headers: &HeaderMap, expected: &str) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if expected.is_empty() {
        return Ok(());
    }
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if auth == format!("Bearer {expected}") {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "Invalid or missing Bearer token" })),
        ))
    }
}

fn actor_from_headers(headers: &HeaderMap) -> String {
    headers
        .get("x-zahl-actor")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "SUPERADMIN".to_string())
}

fn map_core_err(resp: &CoreResponse) -> (StatusCode, Json<serde_json::Value>) {
    let err = resp.error.as_ref();
    let code = err.map(|e| e.code).unwrap_or(ErrorCode::Internal as i32);
    let msg = err
        .map(|e| e.message.clone())
        .unwrap_or_else(|| "Unknown core error".into());
    let status = match ErrorCode::try_from(code).unwrap_or(ErrorCode::Internal) {
        ErrorCode::InvalidArgument => StatusCode::BAD_REQUEST,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        ErrorCode::Unauthorized => StatusCode::FORBIDDEN,
        ErrorCode::InsufficientFunds | ErrorCode::CapExceeded => StatusCode::PAYMENT_REQUIRED,
        ErrorCode::CircuitBreakerOpen => StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::CopyLimitExceeded | ErrorCode::ContrabandDetected => StatusCode::FORBIDDEN,
        ErrorCode::Conflict => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "ok": false, "code": code, "error": msg })))
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/citizens", post(create_citizen).get(list_citizens))
        .route("/api/v1/citizens/{citizen_id}/fork", post(fork_citizen))
        .route("/api/v1/bank/balance/{account_id}", get(get_balance))
        .route("/api/v1/bank/ledger", get(list_ledger))
        .route("/api/v1/bank/mint", post(mint_currency))
        .route("/api/v1/bank/transfer", post(transfer_funds))
        .route("/api/v1/bank/policies", post(set_spending_policy))
        .route("/api/v1/bank/circuit-breaker/reset", post(reset_breaker))
        .route("/api/v1/bank/loans", post(create_loan))
        .route("/api/v1/bank/loans/{loan_id}/installment", post(process_installment))
        .route("/api/v1/blobs", post(upload_and_mint_blob))
        .route("/api/v1/blobs/{sha256}", get(download_blob))
        .route("/api/v1/market/listings", post(create_listing))
        .route("/api/v1/market/listings/{listing_id}/buy", post(buy_listing))
        .route("/api/v1/contracts", post(create_contract))
        .route("/api/v1/contracts/{contract_id}/submit", post(submit_contract))
        .route("/api/v1/police/audit", post(run_police_audit))
        .route("/api/v1/court/cases", get(list_court_cases))
        .route("/api/v1/court/cases/{case_id}/hitl-override", post(hitl_override))
        .route("/api/v1/ratings", post(submit_rating))
        .route("/api/v1/comms/messages", post(send_comms_message))
        .route("/api/v1/storage/leases", post(lease_storage))
        .route("/api/v1/secrets/capability-token", post(mint_capability_token))
        .route("/api/v1/openrouter/chat", post(openrouter_chat))
        // Milestone 2: Real-time Event Bus (SSE), Citizen Runtime, Police Patrol, Chrome CDP & MCP
        .route("/api/v1/events/stream", get(events_stream))
        .route("/api/v1/runtime/wake/{citizen_id}", post(wake_citizen_handler))
        .route("/api/v1/police/patrol", post(police_patrol_handler))
        .route("/api/v1/browser/sessions", post(browser_create_session).get(browser_list_sessions))
        .route("/api/v1/browser/sessions/{session_id}", delete(browser_close_session))
        .route("/api/v1/browser/sessions/{session_id}/navigate", post(browser_navigate))
        .route("/api/v1/browser/sessions/{session_id}/takeover", post(browser_takeover))
        .route("/api/v1/browser/sessions/{session_id}/ws", get(browser_ws_handler))
        .route("/mcp", post(mcp_handler))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn health(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .core
        .request("SYSTEM", core_request::Payload::Ping(PingReq {}))
        .await
    {
        Ok(resp) if resp.ok => {
            if let Some(core_response::Payload::Ping(p)) = resp.payload {
                return (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "gateway_version": env!("CARGO_PKG_VERSION"),
                        "core_version": p.core_version,
                        "uptime_ms": p.uptime_ms,
                        "citizen_count": p.citizen_count,
                        "ledger_tx_count": p.ledger_tx_count,
                    })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(resp) => map_core_err(&resp),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct CreateCitizenBody {
    handle: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    group_id: String,
    #[serde(default)]
    system_prompt: String,
    #[serde(default)]
    bio: String,
    #[serde(default)]
    initial_zusd_micros: i64,
}

async fn create_citizen(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<CreateCitizenBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let actor = actor_from_headers(&headers);
    let resp = st
        .core
        .request(
            actor,
            core_request::Payload::CreateCitizen(CreateCitizenReq {
                handle: b.handle,
                display_name: b.display_name,
                group_id: b.group_id,
                soul: Some(CitizenSoul {
                    system_prompt: b.system_prompt,
                    bio: b.bio,
                    specializations: vec![],
                    default_model: "openrouter/auto".into(),
                    heartbeat_enabled: false,
                    heartbeat_interval_secs: 0,
                    allowed_tools: vec![],
                }),
                initial_zusd_micros: b.initial_zusd_micros,
            }),
        )
        .await;
    match resp {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Citizen(c)) = r.payload {
                if let Some(cit) = c.citizen {
                    return (
                        StatusCode::CREATED,
                        Json(json!({
                            "ok": true,
                            "citizen_id": cit.citizen_id,
                            "handle": cit.handle,
                            "display_name": cit.display_name,
                            "group_id": cit.group_id,
                            "system_prompt": cit.soul.map(|s| s.system_prompt).unwrap_or_default(),
                        })),
                    );
                }
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

async fn list_citizens(State(st): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::ListCitizens(ListCitizensReq {}),
        )
        .await
    {
        Ok(r) if r.ok => {
            let items: Vec<_> = match r.payload {
                Some(core_response::Payload::ListCitizens(list)) => list
                    .citizens
                    .into_iter()
                    .map(|c| {
                        json!({
                            "citizen_id": c.citizen_id,
                            "handle": c.handle,
                            "display_name": c.display_name,
                            "group_id": c.group_id,
                            "status": c.status,
                            "parent_citizen_id": c.lineage.as_ref().map(|l| l.parent_citizen_id.clone()).unwrap_or_default(),
                        })
                    })
                    .collect(),
                _ => vec![],
            };
            (StatusCode::OK, Json(json!({ "ok": true, "citizens": items })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct ForkCitizenBody {
    child_handle: String,
    #[serde(default)]
    child_display_name: String,
    #[serde(default)]
    fork_context: String,
    seed_zusd_micros: i64,
    #[serde(default)]
    memory_summary_append: String,
}

async fn fork_citizen(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(citizen_id): Path<String>,
    Json(b): Json<ForkCitizenBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::ForkCitizen(ForkCitizenReq {
                parent_citizen_id: citizen_id,
                child_handle: b.child_handle,
                child_display_name: b.child_display_name,
                fork_context: b.fork_context,
                seed_zusd_micros: b.seed_zusd_micros,
                memory_summary_append: b.memory_summary_append,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Citizen(c)) = r.payload {
                if let Some(cit) = c.citizen {
                    let ln = cit.lineage.unwrap_or_default();
                    return (
                        StatusCode::CREATED,
                        Json(json!({
                            "ok": true,
                            "citizen_id": cit.citizen_id,
                            "handle": cit.handle,
                            "parent_citizen_id": ln.parent_citizen_id,
                            "seed_tx_id": ln.seed_tx_id,
                        })),
                    );
                }
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct BalanceQuery {
    #[serde(default = "default_zusd")]
    currency: String,
}
fn default_zusd() -> String {
    "ZUSD".into()
}

async fn get_balance(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(account_id): Path<String>,
    Query(q): Query<BalanceQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::GetBalance(GetBalanceReq {
                account_id,
                currency: q.currency,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Balance(b)) = r.payload {
                let amt = b.balance.unwrap_or_default();
                let br = b.breaker.unwrap_or_default();
                return (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "account_id": b.account_id,
                        "currency": amt.currency,
                        "amount_micros": amt.amount_micros,
                        "circuit_breaker_open": br.status == CircuitBreakerStatus::Open as i32,
                        "daily_spent_micros": br.daily_spent_micros,
                    })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct LimitQuery {
    #[serde(default = "default_limit")]
    limit: i32,
}
fn default_limit() -> i32 {
    50
}

async fn list_ledger(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LimitQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::ListLedger(ListLedgerReq { limit: q.limit }),
        )
        .await
    {
        Ok(r) if r.ok => {
            let txs: Vec<_> = match r.payload {
                Some(core_response::Payload::ListLedger(l)) => l
                    .txs
                    .into_iter()
                    .map(|tx| {
                        json!({
                            "tx_id": tx.tx_id,
                            "kind": tx.kind,
                            "memo": tx.memo,
                            "reference_id": tx.reference_id,
                            "created_at_ms": tx.created_at_ms,
                            "lines": tx.lines.into_iter().map(|ln| json!({
                                "account_id": ln.account_id,
                                "currency": ln.currency,
                                "delta_micros": ln.delta_micros,
                            })).collect::<Vec<_>>(),
                        })
                    })
                    .collect(),
                _ => vec![],
            };
            (StatusCode::OK, Json(json!({ "ok": true, "txs": txs })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct MintBody {
    ticker: String,
    #[serde(default)]
    name: String,
    recipient_account_id: String,
    amount_micros: i64,
}

async fn mint_currency(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<MintBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::MintCurrency(MintCurrencyReq {
                ticker: b.ticker,
                name: b.name,
                recipient_account_id: b.recipient_account_id,
                amount_micros: b.amount_micros,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            let tx_id = match r.payload {
                Some(core_response::Payload::JournalTx(j)) => {
                    j.tx.map(|t| t.tx_id).unwrap_or_default()
                }
                _ => String::new(),
            };
            (StatusCode::CREATED, Json(json!({ "ok": true, "tx_id": tx_id })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct TransferBody {
    from_account_id: String,
    to_account_id: String,
    #[serde(default = "default_zusd")]
    currency: String,
    amount_micros: i64,
    #[serde(default)]
    memo: String,
}

async fn transfer_funds(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<TransferBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::Transfer(TransferReq {
                from_account_id: b.from_account_id,
                to_account_id: b.to_account_id,
                amount: Some(CurrencyAmount {
                    currency: b.currency,
                    amount_micros: b.amount_micros,
                }),
                memo: b.memo,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            let tx_id = match r.payload {
                Some(core_response::Payload::JournalTx(j)) => {
                    j.tx.map(|t| t.tx_id).unwrap_or_default()
                }
                _ => String::new(),
            };
            (StatusCode::OK, Json(json!({ "ok": true, "tx_id": tx_id })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct PolicyBody {
    target_id: String,
    #[serde(default)]
    is_group: bool,
    daily_cap_micros: i64,
    monthly_cap_micros: i64,
    #[serde(default = "default_burst_window")]
    burst_window_secs: i64,
    #[serde(default)]
    burst_max_micros: i64,
    #[serde(default = "default_burst_calls")]
    burst_max_calls: i32,
}
fn default_burst_window() -> i64 {
    60
}
fn default_burst_calls() -> i32 {
    30
}

async fn set_spending_policy(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<PolicyBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::SetSpendingPolicy(SetSpendingPolicyReq {
                policy: Some(SpendingPolicy {
                    target_id: b.target_id,
                    is_group: b.is_group,
                    daily_cap_micros: b.daily_cap_micros,
                    monthly_cap_micros: b.monthly_cap_micros,
                    burst_window_secs: b.burst_window_secs,
                    burst_max_micros: b.burst_max_micros,
                    burst_max_calls: b.burst_max_calls,
                }),
            }),
        )
        .await
    {
        Ok(r) if r.ok => (StatusCode::OK, Json(json!({ "ok": true }))),
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct ResetBreakerBody {
    target_id: String,
}

async fn reset_breaker(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<ResetBreakerBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::ResetCircuitBreaker(ResetCircuitBreakerReq {
                target_id: b.target_id,
            }),
        )
        .await
    {
        Ok(r) if r.ok => (StatusCode::OK, Json(json!({ "ok": true }))),
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct CreateLoanBody {
    lender_id: String,
    borrower_id: String,
    #[serde(default = "default_zusd")]
    currency: String,
    principal_micros: i64,
    apr_bps: i32,
    repayment_interval_ms: i64,
    total_installments: i32,
    #[serde(default)]
    late_penalty_micros: i64,
    #[serde(default)]
    collateral_slot_ids: Vec<String>,
}

async fn create_loan(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<CreateLoanBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let collateral = b
        .collateral_slot_ids
        .into_iter()
        .map(|s| CollateralLock {
            kind: "COPY_SLOT".into(),
            asset_ref: s,
            amount_micros: 0,
        })
        .collect();
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::CreateLoan(CreateLoanReq {
                lender_id: b.lender_id,
                borrower_id: b.borrower_id,
                principal: Some(CurrencyAmount {
                    currency: b.currency,
                    amount_micros: b.principal_micros,
                }),
                apr_bps: b.apr_bps,
                repayment_interval_ms: b.repayment_interval_ms,
                total_installments: b.total_installments,
                late_penalty_micros: b.late_penalty_micros,
                collateral,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Loan(l)) = r.payload {
                if let Some(loan) = l.loan {
                    return (
                        StatusCode::CREATED,
                        Json(json!({
                            "ok": true,
                            "loan_id": loan.loan_id,
                            "remaining_micros": loan.remaining_micros,
                            "status": loan.status,
                        })),
                    );
                }
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

async fn process_installment(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(loan_id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::ProcessLoanInstallment(ProcessLoanInstallmentReq {
                loan_id,
                force_default_check: true,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Loan(l)) = r.payload {
                if let Some(loan) = l.loan {
                    return (
                        StatusCode::OK,
                        Json(json!({
                            "ok": true,
                            "loan_id": loan.loan_id,
                            "paid_installments": loan.paid_installments,
                            "remaining_micros": loan.remaining_micros,
                            "status": loan.status,
                        })),
                    );
                }
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct UploadBlobBody {
    creator_id: String,
    title: String,
    kind: String,
    content_base64: String,
    max_copies: i32,
    #[serde(default = "default_vis")]
    visibility: String, // "OPAQUE_EXECUTABLE", "INSPECTABLE_LICENSED", "PUBLIC"
}
fn default_vis() -> String {
    "INSPECTABLE_LICENSED".into()
}

async fn upload_and_mint_blob(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<UploadBlobBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let bytes = match STANDARD.decode(b.content_base64.trim()) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": format!("Invalid base64: {e}") })),
            )
        }
    };
    let stored = match st.blobs.put(&bytes).await {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    let vis = match b.visibility.to_ascii_uppercase().as_str() {
        "OPAQUE_EXECUTABLE" => ArtifactVisibility::OpaqueExecutable as i32,
        "PUBLIC" => ArtifactVisibility::Public as i32,
        _ => ArtifactVisibility::InspectableLicensed as i32,
    };
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::MintArtifact(MintArtifactReq {
                creator_id: b.creator_id,
                title: b.title,
                kind: b.kind,
                sha256_hash: stored.sha256.clone(),
                size_bytes: stored.size_bytes as i64,
                max_copies: b.max_copies,
                visibility: vis,
                fingerprint_minhash: stored.fingerprint_minhash.clone(),
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::ArtifactMint(m)) = r.payload {
                let art = m.artifact.unwrap_or_default();
                let slots: Vec<_> = m
                    .slots
                    .into_iter()
                    .map(|s| json!({ "slot_id": s.slot_id, "copy_index": s.copy_index, "owner_id": s.owner_id }))
                    .collect();
                return (
                    StatusCode::CREATED,
                    Json(json!({
                        "ok": true,
                        "artifact_id": art.artifact_id,
                        "sha256": stored.sha256,
                        "fingerprint_minhash": stored.fingerprint_minhash,
                        "max_copies": art.max_copies,
                        "slots": slots,
                    })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct BlobReadQuery {
    #[serde(default = "default_true")]
    raw: bool,
}
fn default_true() -> bool {
    true
}

async fn download_blob(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(sha256): Path<String>,
    Query(q): Query<BlobReadQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let actor = actor_from_headers(&headers);
    let acl = st
        .core
        .request(
            actor.clone(),
            core_request::Payload::CheckBlobAccess(CheckBlobAccessReq {
                citizen_id: actor,
                sha256_hash: sha256.clone(),
                wants_raw_read: q.raw,
            }),
        )
        .await;
    match acl {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::BlobAccess(a)) = r.payload {
                if !a.allowed {
                    return (
                        StatusCode::FORBIDDEN,
                        Json(json!({ "ok": false, "error": a.reason })),
                    );
                }
                match st.blobs.get(&sha256).await {
                    Ok(bytes) => (
                        StatusCode::OK,
                        Json(json!({
                            "ok": true,
                            "sha256": sha256,
                            "slot_id": a.slot_id,
                            "content_base64": STANDARD.encode(bytes),
                        })),
                    ),
                    Err(e) => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "ok": false, "error": e.to_string() })),
                    ),
                }
            } else {
                (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
            }
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct ListSlotBody {
    seller_id: String,
    slot_id: String,
    #[serde(default = "default_zusd")]
    currency: String,
    price_micros: i64,
}

async fn create_listing(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<ListSlotBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::ListSlot(ListSlotReq {
                seller_id: b.seller_id,
                slot_id: b.slot_id,
                price: Some(CurrencyAmount {
                    currency: b.currency,
                    amount_micros: b.price_micros,
                }),
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Listing(l)) = r.payload {
                let lst = l.listing.unwrap_or_default();
                return (
                    StatusCode::CREATED,
                    Json(json!({ "ok": true, "listing_id": lst.listing_id, "slot_id": lst.slot_id })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct BuyListingBody {
    buyer_id: String,
}

async fn buy_listing(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(listing_id): Path<String>,
    Json(b): Json<BuyListingBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::BuyListing(BuyListingReq {
                buyer_id: b.buyer_id,
                listing_id,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Listing(l)) = r.payload {
                let slot = l.transferred_slot.unwrap_or_default();
                return (
                    StatusCode::OK,
                    Json(json!({ "ok": true, "slot_id": slot.slot_id, "new_owner_id": slot.owner_id })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct CreateContractBody {
    buyer_id: String,
    seller_id: String,
    title: String,
    specification: String,
    #[serde(default = "default_zusd")]
    currency: String,
    reward_micros: i64,
    #[serde(default)]
    requires_judge0: bool,
    #[serde(default)]
    deadline_ms: i64,
}

async fn create_contract(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<CreateContractBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::CreateContract(CreateContractReq {
                buyer_id: b.buyer_id,
                seller_id: b.seller_id,
                title: b.title,
                specification: b.specification,
                reward: Some(CurrencyAmount {
                    currency: b.currency,
                    amount_micros: b.reward_micros,
                }),
                requires_judge0: b.requires_judge0,
                judge0_spec: None,
                deadline_ms: b.deadline_ms,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Contract(c)) = r.payload {
                let ctr = c.contract.unwrap_or_default();
                return (
                    StatusCode::CREATED,
                    Json(json!({ "ok": true, "contract_id": ctr.contract_id, "escrow_tx_id": ctr.escrow_tx_id })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct SubmitContractBody {
    submitted_artifact_id: String,
    #[serde(default)]
    judge0_passed: bool,
    #[serde(default)]
    judge0_summary: String,
    #[serde(default)]
    contested: bool,
    #[serde(default)]
    run_judge0_source: Option<String>,
    #[serde(default)]
    run_judge0_language_id: Option<i32>,
    #[serde(default)]
    run_judge0_expected_stdout: Option<String>,
}

async fn submit_contract(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(contract_id): Path<String>,
    Json(b): Json<SubmitContractBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let j0_res = if let (Some(src), Some(lang_id)) = (b.run_judge0_source, b.run_judge0_language_id) {
        match st
            .judge0
            .execute(lang_id, &src, b.run_judge0_expected_stdout.as_deref(), 5000, 128_000)
            .await
        {
            Ok(res) => res,
            Err(e) => Judge0ExecutionResult {
                status_id: 13,
                status_description: format!("Judge0 invocation error: {e}"),
                stdout: String::new(),
                stderr: e.to_string(),
                compile_output: String::new(),
                time_ms: 0,
                memory_kb: 0,
                passed: false,
            },
        }
    } else {
        Judge0ExecutionResult {
            status_id: if b.judge0_passed { 3 } else { 4 },
            status_description: b.judge0_summary,
            stdout: String::new(),
            stderr: String::new(),
            compile_output: String::new(),
            time_ms: 0,
            memory_kb: 0,
            passed: b.judge0_passed,
        }
    };

    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::SubmitContractResult(SubmitContractResultReq {
                contract_id,
                submitted_artifact_id: b.submitted_artifact_id,
                has_judge0_result: true,
                judge0_result: Some(j0_res),
                contested: b.contested,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::Contract(c)) = r.payload {
                let ctr = c.contract.unwrap_or_default();
                let case = c.escalated_case.map(|cs| {
                    json!({ "case_id": cs.case_id, "tier": cs.tier, "status": cs.status })
                });
                return (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "contract_id": ctr.contract_id,
                        "status": ctr.status,
                        "escalated_case": case,
                    })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct PoliceAuditBody {
    target_citizen_id: String,
    scanned_surface: String,
    #[serde(default)]
    observed_hashes: Vec<String>,
    #[serde(default)]
    observed_fingerprints: Vec<String>,
}

async fn run_police_audit(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<PoliceAuditBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            "POLICE",
            core_request::Payload::RunPoliceAudit(RunPoliceAuditReq {
                target_citizen_id: b.target_citizen_id.clone(),
                scanned_surface: b.scanned_surface,
                observed_hashes: b.observed_hashes,
                observed_fingerprints: b.observed_fingerprints,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::PoliceAudit(p)) = r.payload {
                let audit = p.audit.unwrap_or_default();
                if audit.contraband_found && !audit.matched_hash_or_key.is_empty() {
                    let _ = st
                        .blobs
                        .quarantine_citizen_copy(&b.target_citizen_id, &audit.matched_hash_or_key)
                        .await;
                }
                return (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "audit_id": audit.audit_id,
                        "contraband_found": audit.contraband_found,
                        "matched_artifact_id": audit.matched_artifact_id,
                        "filed_case_id": audit.filed_case_id,
                    })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct CourtCasesQuery {
    #[serde(default)]
    only_pending_hitl: bool,
}

async fn list_court_cases(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<CourtCasesQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::ListCourtCases(ListCourtCasesReq {
                only_pending_hitl: q.only_pending_hitl,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            let cases: Vec<_> = match r.payload {
                Some(core_response::Payload::ListCourtCases(l)) => l
                    .cases
                    .into_iter()
                    .map(|c| {
                        json!({
                            "case_id": c.case_id,
                            "kind": c.kind,
                            "plaintiff_id": c.plaintiff_id,
                            "defendant_id": c.defendant_id,
                            "tier": c.tier,
                            "status": c.status,
                            "ruling": c.ruling,
                            "evidence_summary": c.evidence_summary,
                        })
                    })
                    .collect(),
                _ => vec![],
            };
            (StatusCode::OK, Json(json!({ "ok": true, "cases": cases })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct HitlOverrideBody {
    ruling: String, // "APPROVE_FULL", "APPROVE_PARTIAL", "REFUND_ESCROW", "FINE_AND_SEIZE", "DISMISS"
    #[serde(default = "default_zusd")]
    currency: String,
    #[serde(default)]
    fine_or_award_micros: i64,
    #[serde(default)]
    rationale: String,
}

async fn hitl_override(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(case_id): Path<String>,
    Json(b): Json<HitlOverrideBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let ruling = match b.ruling.to_ascii_uppercase().as_str() {
        "APPROVE_FULL" => RulingAction::ApproveFull as i32,
        "APPROVE_PARTIAL" => RulingAction::ApprovePartial as i32,
        "REFUND_ESCROW" => RulingAction::RefundEscrow as i32,
        "FINE_AND_SEIZE" => RulingAction::FineAndSeize as i32,
        _ => RulingAction::Dismiss as i32,
    };
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::HitlOverride(HitlOverrideReq {
                case_id,
                ruling,
                fine_or_award: Some(CurrencyAmount {
                    currency: b.currency,
                    amount_micros: b.fine_or_award_micros,
                }),
                rationale: b.rationale,
            }),
        )
        .await
    {
        Ok(r) if r.ok => (StatusCode::OK, Json(json!({ "ok": true }))),
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct RatingBody {
    rater_id: String,
    target_id: String,
    target_kind: String,
    dimension: String,
    score_bps: i32,
    #[serde(default = "default_weight")]
    weight_volume_micros: i64,
    #[serde(default)]
    comment: String,
    #[serde(default)]
    reference_id: String,
    #[serde(default)]
    is_superadmin_override: bool,
}
fn default_weight() -> i64 {
    1_000_000
}

async fn submit_rating(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<RatingBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::SubmitRating(SubmitRatingReq {
                rater_id: b.rater_id,
                target_id: b.target_id,
                target_kind: b.target_kind,
                dimension: b.dimension,
                score_bps: b.score_bps,
                weight_volume_micros: b.weight_volume_micros,
                comment: b.comment,
                reference_id: b.reference_id,
                is_superadmin_override: b.is_superadmin_override,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::RatingSummary(s)) = r.payload {
                let sum = s.summary.unwrap_or_default();
                return (
                    StatusCode::CREATED,
                    Json(json!({
                        "ok": true,
                        "weighted_score_bps": sum.weighted_score_bps,
                        "total_ratings": sum.total_ratings,
                        "court_convictions": sum.court_convictions,
                        "superadmin_overridden": sum.superadmin_overridden,
                    })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct SendCommsBody {
    #[serde(default)]
    channel_id: String,
    #[serde(default)]
    channel_name: String,
    #[serde(default = "default_ch_kind")]
    channel_kind: String,
    #[serde(default)]
    member_ids: Vec<String>,
    sender_id: String,
    body: String,
    #[serde(default)]
    attachment_hashes: Vec<String>,
}
fn default_ch_kind() -> String {
    "PUBLIC_CHANNEL".into()
}

async fn send_comms_message(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<SendCommsBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let kind = match b.channel_kind.to_ascii_uppercase().as_str() {
        "P2P_DM" => ChannelKind::P2pDm as i32,
        "PRIVATE_GROUP" => ChannelKind::PrivateGroup as i32,
        "PUBLIC_BROADCAST" => ChannelKind::PublicBroadcast as i32,
        _ => ChannelKind::PublicChannel as i32,
    };
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::SendCommsMessage(SendCommsMessageReq {
                channel_id: b.channel_id,
                channel_name: b.channel_name,
                channel_kind: kind,
                member_ids: b.member_ids,
                sender_id: b.sender_id,
                body: b.body,
                attachment_hashes: b.attachment_hashes,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::CommsMessage(m)) = r.payload {
                let msg = m.message.unwrap_or_default();
                return (
                    StatusCode::CREATED,
                    Json(json!({
                        "ok": true,
                        "channel_id": msg.channel_id,
                        "message_id": msg.message_id,
                    })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct LeaseStorageBody {
    citizen_id: String,
    kind: String, // "BLOB", "JSONB_TABLE", "VALKEY_CACHE"
    namespace_name: String,
    quota_bytes: i64,
    days: i32,
}

async fn lease_storage(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<LeaseStorageBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let kind = match b.kind.to_ascii_uppercase().as_str() {
        "JSONB_TABLE" => StorageKind::JsonbTable as i32,
        "VALKEY_CACHE" => StorageKind::ValkeyCache as i32,
        _ => StorageKind::Blob as i32,
    };
    match st
        .core
        .request(
            actor_from_headers(&headers),
            core_request::Payload::LeaseStorage(LeaseStorageReq {
                citizen_id: b.citizen_id,
                kind,
                namespace_name: b.namespace_name,
                quota_bytes: b.quota_bytes,
                days: b.days,
            }),
        )
        .await
    {
        Ok(r) if r.ok => {
            if let Some(core_response::Payload::StorageLease(l)) = r.payload {
                let ls = l.lease.unwrap_or_default();
                return (
                    StatusCode::CREATED,
                    Json(json!({ "ok": true, "lease_id": ls.lease_id, "paid_until_ms": ls.paid_until_ms })),
                );
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false })))
        }
        Ok(r) => map_core_err(&r),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[derive(Deserialize)]
struct MintCapBody {
    citizen_id: String,
    task_id: String,
    scope: String,
    max_zusd_micros: i64,
    #[serde(default = "default_ttl")]
    ttl_secs: i64,
}
fn default_ttl() -> i64 {
    900
}

#[derive(Serialize)]
struct MintCapResp {
    ok: bool,
    token: String,
    exp_ms: i64,
}

async fn mint_capability_token(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<MintCapBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let exp_ms = Utc::now().timestamp_millis() + (b.ttl_secs.max(10) * 1000);
    let claims = CapabilityClaims {
        citizen_id: b.citizen_id,
        task_id: b.task_id,
        scope: b.scope,
        max_zusd_micros: b.max_zusd_micros,
        exp_ms,
    };
    match st.secrets.mint_capability_token(&claims) {
        Ok(token) => (
            StatusCode::CREATED,
            Json(serde_json::to_value(MintCapResp { ok: true, token, exp_ms }).unwrap()),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn openrouter_chat(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OpenRouterChatRequest>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st.openrouter.chat(&st.core, &st.secrets, req).await {
        Ok(resp) => (StatusCode::OK, Json(json!({ "ok": true, "result": resp }))),
        Err(e) => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

// ------------------------------------------------------------------
// Milestone 2 Handlers: SSE Events, Runtime, Police Patrol, Browser CDP & MCP
// ------------------------------------------------------------------

async fn events_stream(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<
    Sse<impl futures_util::Stream<Item = Result<SseEvent, Infallible>>>,
    (StatusCode, Json<serde_json::Value>),
> {
    check_auth(&headers, &st.bearer_token)?;
    let rx = st.events.subscribe();
    let stream = async_stream_events(rx);
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

fn async_stream_events(
    rx: tokio::sync::broadcast::Receiver<crate::events::SocietyEvent>,
) -> impl futures_util::Stream<Item = Result<SseEvent, Infallible>> {
    futures_util::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into());
                    let sse = SseEvent::default().event(ev.topic).data(data);
                    return Some((Ok(sse), rx));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
}

async fn wake_citizen_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(citizen_id): Path<String>,
    Json(req): Json<WakeCitizenRequest>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st.runtime.wake_citizen(&citizen_id, req).await {
        Ok(res) => (StatusCode::OK, Json(json!({ "ok": true, "result": res }))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct PatrolBody {
    #[serde(default)]
    citizen_ids: Option<Vec<String>>,
}

async fn police_patrol_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<PatrolBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .runtime
        .run_police_patrol(st.blobs.root_path(), b.citizen_ids)
        .await
    {
        Ok(reports) => (StatusCode::OK, Json(json!({ "ok": true, "reports": reports }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct CreateBrowserBody {
    citizen_id: String,
    #[serde(default = "default_url")]
    url: String,
    #[serde(default = "default_w")]
    viewport_width: u32,
    #[serde(default = "default_h")]
    viewport_height: u32,
}
fn default_url() -> String {
    "about:blank".into()
}
fn default_w() -> u32 {
    1280
}
fn default_h() -> u32 {
    720
}

async fn browser_create_session(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<CreateBrowserBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st
        .browser
        .create_session(&b.citizen_id, &b.url, b.viewport_width, b.viewport_height)
        .await
    {
        Ok(info) => (StatusCode::CREATED, Json(json!({ "ok": true, "session": info }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn browser_list_sessions(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let sessions = st.browser.list_sessions().await;
    (StatusCode::OK, Json(json!({ "ok": true, "sessions": sessions })))
}

async fn browser_close_session(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st.browser.close_session(&session_id).await {
        Ok(closed) => (StatusCode::OK, Json(json!({ "ok": true, "closed": closed }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct BrowserNavigateBody {
    url: String,
    #[serde(default)]
    is_human: bool,
}

async fn browser_navigate(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(b): Json<BrowserNavigateBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let actor = actor_from_headers(&headers);
    let is_human = b.is_human || actor == "SUPERADMIN";
    match st.browser.navigate(&session_id, &b.url, is_human).await {
        Ok(info) => (StatusCode::OK, Json(json!({ "ok": true, "session": info }))),
        Err(e) => {
            let msg = e.to_string();
            let code = if msg.starts_with("LOCKED:") {
                StatusCode::LOCKED
            } else {
                StatusCode::NOT_FOUND
            };
            (code, Json(json!({ "ok": false, "error": msg })))
        }
    }
}

#[derive(Deserialize)]
struct TakeoverBody {
    enabled: bool,
}

async fn browser_takeover(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(b): Json<TakeoverBody>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    match st.browser.set_takeover(&session_id, b.enabled).await {
        Ok(info) => (StatusCode::OK, Json(json!({ "ok": true, "session": info }))),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn browser_ws_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e.into_response();
    }
    ws.on_upgrade(move |socket| handle_browser_ws(st, session_id, socket))
}

async fn handle_browser_ws(st: AppState, session_id: String, socket: WebSocket) {
    let Ok((initial_frame, mut rx)) = st.browser.subscribe_frames(&session_id).await else {
        return;
    };
    let (mut sender, mut receiver) = socket.split();

    // Send initial frame immediately on connect
    if let Ok(txt) = serde_json::to_string(&initial_frame) {
        let _ = sender.send(WsMessage::Text(txt.into())).await;
    }

    let send_task = tokio::spawn(async move {
        while let Ok(frame) = rx.recv().await {
            if let Ok(txt) = serde_json::to_string(&frame) {
                if sender.send(WsMessage::Text(txt.into())).await.is_err() {
                    break;
                }
            }
        }
    });

    let browser = st.browser.clone();
    let sid = session_id.clone();
    while let Some(Ok(msg)) = receiver.next().await {
        if let WsMessage::Text(txt) = msg {
            if let Ok(ev) = serde_json::from_str::<BrowserInputEvent>(&txt) {
                let _ = browser.dispatch_input(&sid, ev).await;
            }
        } else if let WsMessage::Close(_) = msg {
            break;
        }
    }
    send_task.abort();
}

async fn mcp_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<JsonRpcRequest>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&headers, &st.bearer_token) {
        return e;
    }
    let actor = actor_from_headers(&headers);
    let resp = handle_mcp(&st, &actor, req).await;
    (StatusCode::OK, Json(serde_json::to_value(resp).unwrap()))
}

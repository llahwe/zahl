use anyhow::Result;
use std::sync::Arc;
use zahl_be_gateway::api::{router, AppState};
use zahl_be_gateway::blobstore::BlobStore;
use zahl_be_gateway::ipc::CoreClient;
use zahl_be_gateway::judge0::Judge0Client;
use zahl_be_gateway::openrouter::OpenRouterProxy;
use zahl_be_gateway::secrets::SecretBroker;

#[tokio::main]
async fn main() -> Result<()> {
    let bind_addr =
        std::env::var("ZAHL_GATEWAY_BIND").unwrap_or_else(|_| "127.0.0.1:8420".to_string());
    let core_socket =
        std::env::var("ZAHL_CORE_SOCKET").unwrap_or_else(|_| "/tmp/zahl-core.sock".to_string());
    let blob_root =
        std::env::var("ZAHL_BLOB_ROOT").unwrap_or_else(|_| "/tmp/zahl-blobs".to_string());
    let judge0_url =
        std::env::var("ZAHL_JUDGE0_URL").unwrap_or_else(|_| "http://127.0.0.1:2358".to_string());
    let op_vault = std::env::var("ZAHL_OP_VAULT").unwrap_or_else(|_| "Zahl".to_string());
    let bearer_token = std::env::var("ZAHL_BEARER_TOKEN").unwrap_or_default();
    let signing_key = std::env::var("ZAHL_CAP_SIGNING_KEY")
        .unwrap_or_else(|_| "zahl-local-dev-signing-key-change-in-prod".to_string())
        .into_bytes();

    let state = AppState {
        core: Arc::new(CoreClient::new(&core_socket)),
        blobs: BlobStore::new(&blob_root),
        secrets: SecretBroker::new(signing_key, op_vault),
        openrouter: OpenRouterProxy::new(60, 60),
        judge0: Judge0Client::new(judge0_url),
        bearer_token,
    };

    let app = router(state);
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    eprintln!(
        "[zahl-be-gateway] Rust edge gateway listening on http://{} (core={})",
        bind_addr, core_socket
    );
    axum::serve(listener, app).await?;
    Ok(())
}

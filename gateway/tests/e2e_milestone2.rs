use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use uuid::Uuid;
use zahl_be_gateway::api::{router, AppState};
use zahl_be_gateway::blobstore::BlobStore;
use zahl_be_gateway::browser::BrowserManager;
use zahl_be_gateway::events::EventBus;
use zahl_be_gateway::ipc::CoreClient;
use zahl_be_gateway::judge0::Judge0Client;
use zahl_be_gateway::openrouter::OpenRouterProxy;
use zahl_be_gateway::runtime::SocietyRuntime;
use zahl_be_gateway::secrets::SecretBroker;

struct CoreGuard(Child);
impl Drop for CoreGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_ocaml_core(sock: &str, wal: &str) -> CoreGuard {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let core_exe = manifest_dir
        .parent()
        .unwrap()
        .join("core/_build/default/bin/main.exe");
    let child = Command::new(core_exe)
        .env("ZAHL_CORE_SOCKET", sock)
        .env("ZAHL_CORE_WAL", wal)
        .stderr(Stdio::null())
        .spawn()
        .expect("Failed to spawn zahl-be-core");
    CoreGuard(child)
}

async fn wait_for_socket(sock: &str) {
    for _ in 0..50 {
        if std::path::Path::new(sock).exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("Timed out waiting for socket {sock}");
}

#[tokio::test]
async fn e2e_milestone2_runtime_police_browser_ws_and_mcp() {
    let run_id = Uuid::new_v4();
    let sock = format!("/tmp/zahl-m2-{run_id}.sock");
    let wal = format!("/tmp/zahl-m2-{run_id}.wal");
    let blob_root = format!("/tmp/zahl-m2-blobs-{run_id}");
    let bearer = "m2-secret-token";

    let _core = spawn_ocaml_core(&sock, &wal);
    wait_for_socket(&sock).await;

    let core = Arc::new(CoreClient::new(&sock));
    let blobs = BlobStore::new(&blob_root);
    let secrets = SecretBroker::new(b"m2-signing-key-32-bytes-minimum!".to_vec(), "Zahl");
    let openrouter = OpenRouterProxy::new(60, 100);
    let judge0 = Judge0Client::new("http://127.0.0.1:2358");
    let events = EventBus::new(128);
    let runtime = SocietyRuntime::new(
        core.clone(),
        blobs.clone(),
        secrets.clone(),
        openrouter.clone(),
        events.clone(),
    );
    let browser = BrowserManager::new("http://127.0.0.1:19222", events.clone());
    let mut sub_rx = events.subscribe();

    let state = AppState {
        core,
        blobs,
        secrets,
        openrouter,
        judge0,
        events,
        runtime,
        browser,
        bearer_token: bearer.to_string(),
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    tokio::spawn(async move {
        axum::serve(listener, router(state)).await.unwrap();
    });

    let http = reqwest::Client::new();
    let auth = format!("Bearer {bearer}");

    // 1. Streamable HTTP MCP: initialize -> tools/list -> tools/call (create citizen + ping)
    let mcp_init: Value = http
        .post(format!("{base}/mcp"))
        .header("authorization", &auth)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mcp_init["result"]["serverInfo"]["name"], "zahl-be-mcp");

    let mcp_tools: Value = http
        .post(format!("{base}/mcp"))
        .header("authorization", &auth)
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(mcp_tools["result"]["tools"].as_array().unwrap().len() >= 8);

    let mcp_create: Value = http
        .post(format!("{base}/mcp"))
        .header("authorization", &auth)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "zahl_create_citizen",
                "arguments": {
                    "handle": "eve",
                    "display_name": "Eve Autonomous",
                    "initial_zusd_micros": 5_000_000
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let eve_id = mcp_create["result"]["structuredContent"]["citizen_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mcp_create_smuggler: Value = http
        .post(format!("{base}/mcp"))
        .header("authorization", &auth)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "zahl_create_citizen",
                "arguments": {
                    "handle": "smuggler",
                    "display_name": "Sam Smuggler",
                    "initial_zusd_micros": 2_000_000
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let smuggler_id = mcp_create_smuggler["result"]["structuredContent"]["citizen_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Event-Driven Citizen Runtime: wake Eve -> executes SendComms directive + emits EventBus event!
    let directive = json!({
        "action": "send_comms",
        "channel_id": "general",
        "channel_name": "#general",
        "body": "Hello society from autonomous Eve!"
    })
    .to_string();
    let wake: Value = http
        .post(format!("{base}/api/v1/runtime/wake/{eve_id}"))
        .header("authorization", &auth)
        .json(&json!({
            "trigger": "HEARTBEAT",
            "prompt": "Introduce yourself to #general",
            "max_cost_micros": 200_000,
            "mock_llm_output": directive
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(wake["ok"], true);
    assert_eq!(wake["result"]["executed_action"]["action"], "send_comms");
    let ev = tokio::time::timeout(Duration::from_secs(2), sub_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev.topic, "comms");

    // 3. Police Patrol Sweep: Eve mints a k=1 secret; Smuggler plants a stolen copy in their workspace!
    let secret_doc = b"Top secret k-copy trading strategy alpha bravo charlie delta echo foxtrot";
    let _minted: Value = http
        .post(format!("{base}/api/v1/blobs"))
        .header("authorization", &auth)
        .json(&json!({
            "creator_id": eve_id,
            "title": "Secret Trading Strategy",
            "kind": "CODE",
            "content_base64": STANDARD.encode(secret_doc),
            "max_copies": 1,
            "visibility": "INSPECTABLE_LICENSED"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Plant illicit copy in Smuggler's workspace folder
    let smuggler_dir = PathBuf::from(&blob_root).join("citizens").join(&smuggler_id);
    tokio::fs::create_dir_all(&smuggler_dir).await.unwrap();
    let contraband_file = smuggler_dir.join("stolen_strategy.txt");
    tokio::fs::write(&contraband_file, secret_doc).await.unwrap();
    assert!(contraband_file.exists());

    // Run Police Patrol -> catches Smuggler, deletes contraband file from disk, files Court case!
    let patrol: Value = http
        .post(format!("{base}/api/v1/police/patrol"))
        .header("authorization", &auth)
        .json(&json!({ "citizen_ids": [eve_id, smuggler_id] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patrol["ok"], true);
    let reports = patrol["reports"].as_array().unwrap();
    let smuggler_rep = reports
        .iter()
        .find(|r| r["citizen_id"] == smuggler_id)
        .unwrap();
    assert_eq!(smuggler_rep["contraband_found"], true);
    assert!(!contraband_file.exists(), "Contraband file must be quarantined/deleted from disk!");

    // 4. Interactive Browser CDP Session + Live WebSocket Screencast + Human Take Over!
    let brw: Value = http
        .post(format!("{base}/api/v1/browser/sessions"))
        .header("authorization", &auth)
        .json(&json!({
            "citizen_id": eve_id,
            "url": "https://zahl.ai",
            "viewport_width": 1280,
            "viewport_height": 720
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(brw["ok"], true);
    let sid = brw["session"]["session_id"].as_str().unwrap().to_string();

    // Connect WebSocket screencast client (simulating zahl-fe <canvas>)
    let mut ws_req = format!("ws://{addr}/api/v1/browser/sessions/{sid}/ws")
        .into_client_request()
        .unwrap();
    ws_req
        .headers_mut()
        .insert("authorization", auth.parse().unwrap());
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(ws_req).await.unwrap();

    // Initial frame arrives immediately upon connecting
    let first_msg = ws_stream.next().await.unwrap().unwrap();
    let first_frame: Value = serde_json::from_str(first_msg.to_text().unwrap()).unwrap();
    assert_eq!(first_frame["session_id"], sid);
    assert_eq!(first_frame["url"], "https://zahl.ai");

    // Human activates Take Over -> agent navigation is rejected with 423 Locked!
    let take_on = http
        .post(format!("{base}/api/v1/browser/sessions/{sid}/takeover"))
        .header("authorization", &auth)
        .json(&json!({ "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(take_on.status(), 200);

    let agent_nav_locked = http
        .post(format!("{base}/api/v1/browser/sessions/{sid}/navigate"))
        .header("authorization", &auth)
        .header("x-zahl-actor", &eve_id)
        .json(&json!({ "url": "https://evil.example", "is_human": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_nav_locked.status(), 423);

    // Human sends live interactive click & navigate over WebSocket -> updated frame streams back!
    ws_stream
        .send(tokio_tungstenite::tungstenite::Message::Text(
            json!({ "type": "mouse", "action": "mousePressed", "x": 420.0, "y": 210.0 })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    // Drain takeover frame + mouse click frame
    let mut saw_human_mode = false;
    for _ in 0..3 {
        if let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_millis(500), ws_stream.next()).await
        {
            let f: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if f["human_takeover"] == true {
                saw_human_mode = true;
            }
        }
    }
    assert!(saw_human_mode, "Expected live WebSocket screencast frame reflecting human_takeover=true");

    // Release takeover -> agent can navigate again!
    let take_off = http
        .post(format!("{base}/api/v1/browser/sessions/{sid}/takeover"))
        .header("authorization", &auth)
        .json(&json!({ "enabled": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(take_off.status(), 200);

    let agent_nav_ok = http
        .post(format!("{base}/api/v1/browser/sessions/{sid}/navigate"))
        .header("authorization", &auth)
        .header("x-zahl-actor", &eve_id)
        .json(&json!({ "url": "https://docs.zahl.ai", "is_human": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_nav_ok.status(), 200);

    // Cleanup
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_file(&wal);
    let _ = std::fs::remove_dir_all(&blob_root);
}

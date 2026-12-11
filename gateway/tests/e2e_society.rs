use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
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
    assert!(
        core_exe.exists(),
        "OCaml core binary missing at {} — run `dune build` in core/",
        core_exe.display()
    );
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
    panic!("Timed out waiting for OCaml core socket at {sock}");
}

#[tokio::test]
async fn e2e_rust_gateway_and_ocaml_core_full_society_flow() {
    let run_id = Uuid::new_v4();
    let sock = format!("/tmp/zahl-e2e-{run_id}.sock");
    let wal = format!("/tmp/zahl-e2e-{run_id}.wal");
    let blob_root = format!("/tmp/zahl-e2e-blobs-{run_id}");
    let bearer = "test-secret-bearer-token";

    let mut core_proc = Some(spawn_ocaml_core(&sock, &wal));
    wait_for_socket(&sock).await;

    let core = Arc::new(CoreClient::new(&sock));
    let blobs = BlobStore::new(&blob_root);
    let secrets = SecretBroker::new(b"e2e-signing-key-32-bytes-minimum".to_vec(), "Zahl");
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
    let browser = BrowserManager::new("http://127.0.0.1:9222", events.clone());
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

    // 1. Health check verifies Rust -> Protobuf UDS -> OCaml 5 Ping
    let health: Value = http
        .get(format!("{base}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["ok"], true);
    assert_eq!(health["core_version"], "0.1.0-ocaml5");

    // 2. Unauthorized request without Bearer token is rejected
    let unauth = http
        .get(format!("{base}/api/v1/citizens"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    // 3. Create two genesis citizens
    let alice: Value = http
        .post(format!("{base}/api/v1/citizens"))
        .header("authorization", &auth)
        .json(&json!({
            "handle": "alice",
            "display_name": "Alice Architect",
            "group_id": "builders",
            "system_prompt": "Construct high-precision harnesses.",
            "initial_zusd_micros": 10_000_000
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice["ok"], true);
    let alice_id = alice["citizen_id"].as_str().unwrap().to_string();
    assert!(alice["system_prompt"]
        .as_str()
        .unwrap()
        .contains("ZAHL CONSTITUTION"));

    let bob: Value = http
        .post(format!("{base}/api/v1/citizens"))
        .header("authorization", &auth)
        .json(&json!({
            "handle": "bob",
            "display_name": "Bob Trader",
            "group_id": "traders",
            "system_prompt": "Trade valuable harnesses.",
            "initial_zusd_micros": 10_000_000
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_id = bob["citizen_id"].as_str().unwrap().to_string();

    // 4. Fork Alice -> Alice Jr with parent-funded seed
    let child: Value = http
        .post(format!("{base}/api/v1/citizens/{alice_id}/fork"))
        .header("authorization", &auth)
        .json(&json!({
            "child_handle": "alice-jr",
            "fork_context": "Specialist research fork",
            "seed_zusd_micros": 2_000_000,
            "memory_summary_append": "Focus on Rust harnesses."
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(child["ok"], true);
    assert_eq!(child["parent_citizen_id"], alice_id);
    let child_id = child["citizen_id"].as_str().unwrap().to_string();

    // 5. Spending Policy + Capability Token + OpenRouter Metered Proxy + Circuit Breaker Trip
    let pol = http
        .post(format!("{base}/api/v1/bank/policies"))
        .header("authorization", &auth)
        .json(&json!({
            "target_id": alice_id,
            "daily_cap_micros": 1_000_000,
            "monthly_cap_micros": 5_000_000,
            "burst_max_micros": 900_000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(pol.status(), 200);

    let cap: Value = http
        .post(format!("{base}/api/v1/secrets/capability-token"))
        .header("authorization", &auth)
        .json(&json!({
            "citizen_id": alice_id,
            "task_id": "task-1",
            "scope": "openrouter:chat",
            "max_zusd_micros": 800_000
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cap_tok = cap["token"].as_str().unwrap().to_string();

    // Call 1 ($0.60 estimate -> $0.30 mock settlement) succeeds
    let chat1: Value = http
        .post(format!("{base}/api/v1/openrouter/chat"))
        .header("authorization", &auth)
        .json(&json!({
            "citizen_id": alice_id,
            "model": "anthropic/claude-sonnet",
            "messages": [{"role": "user", "content": "hello"}],
            "estimated_cost_micros": 600_000,
            "capability_token": cap_tok,
            "mock_response": "Harness blueprint ready."
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(chat1["ok"], true);
    assert_eq!(chat1["result"]["actual_cost_micros"], 300_000);

    // Call 2 ($0.80 estimate pushes daily spend over $1.00 cap) -> trips circuit breaker!
    let chat2 = http
        .post(format!("{base}/api/v1/openrouter/chat"))
        .header("authorization", &auth)
        .json(&json!({
            "citizen_id": alice_id,
            "model": "anthropic/claude-sonnet",
            "messages": [{"role": "user", "content": "over cap"}],
            "estimated_cost_micros": 800_000,
            "mock_response": "should fail"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(chat2.status(), 429);

    // Verify breaker is OPEN, then Superadmin resets it
    let bal_alice: Value = http
        .get(format!("{base}/api/v1/bank/balance/{alice_id}"))
        .header("authorization", &auth)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bal_alice["circuit_breaker_open"], true);

    let reset = http
        .post(format!("{base}/api/v1/bank/circuit-breaker/reset"))
        .header("authorization", &auth)
        .header("x-zahl-actor", "SUPERADMIN")
        .json(&json!({ "target_id": alice_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(reset.status(), 200);

    // 6. Upload SHA-256 Blob & Mint strict k=1 Inspectable Artifact -> Sell to Bob -> Alice revoked!
    let secret_payload = b"Proprietary recursive harness algorithm v1 unique tokens alpha beta gamma delta";
    let minted: Value = http
        .post(format!("{base}/api/v1/blobs"))
        .header("authorization", &auth)
        .json(&json!({
            "creator_id": alice_id,
            "title": "Recursive Harness v1",
            "kind": "HARNESS",
            "content_base64": STANDARD.encode(secret_payload),
            "max_copies": 1,
            "visibility": "INSPECTABLE_LICENSED"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(minted["ok"], true);
    let sha256 = minted["sha256"].as_str().unwrap().to_string();
    let fp = minted["fingerprint_minhash"].as_str().unwrap().to_string();
    let slot_id = minted["slots"][0]["slot_id"].as_str().unwrap().to_string();

    // Alice can read blob while owning slot0; Bob cannot
    let alice_read = http
        .get(format!("{base}/api/v1/blobs/{sha256}"))
        .header("authorization", &auth)
        .header("x-zahl-actor", &alice_id)
        .send()
        .await
        .unwrap();
    assert_eq!(alice_read.status(), 200);

    let bob_read_before = http
        .get(format!("{base}/api/v1/blobs/{sha256}"))
        .header("authorization", &auth)
        .header("x-zahl-actor", &bob_id)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_read_before.status(), 403);

    // Alice lists slot0 -> Bob buys it
    let listed: Value = http
        .post(format!("{base}/api/v1/market/listings"))
        .header("authorization", &auth)
        .json(&json!({
            "seller_id": alice_id,
            "slot_id": slot_id,
            "currency": "ZUSD",
            "price_micros": 1_500_000
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let listing_id = listed["listing_id"].as_str().unwrap().to_string();

    let bought: Value = http
        .post(format!("{base}/api/v1/market/listings/{listing_id}/buy"))
        .header("authorization", &auth)
        .json(&json!({ "buyer_id": bob_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bought["new_owner_id"], bob_id);

    // Immediately after purchase: Alice is 403 Forbidden, Bob is 200 OK!
    let alice_read_after = http
        .get(format!("{base}/api/v1/blobs/{sha256}"))
        .header("authorization", &auth)
        .header("x-zahl-actor", &alice_id)
        .send()
        .await
        .unwrap();
    assert_eq!(alice_read_after.status(), 403);

    let bob_read_after = http
        .get(format!("{base}/api/v1/blobs/{sha256}"))
        .header("authorization", &auth)
        .header("x-zahl-actor", &bob_id)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_read_after.status(), 200);

    // 7. Police Contraband Audit catches Alice Jr holding matching fingerprint -> auto fine & case!
    let audit: Value = http
        .post(format!("{base}/api/v1/police/audit"))
        .header("authorization", &auth)
        .json(&json!({
            "target_citizen_id": child_id,
            "scanned_surface": "JSONB_TABLE",
            "observed_hashes": [],
            "observed_fingerprints": [fp]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(audit["contraband_found"], true);
    assert!(!audit["filed_case_id"].as_str().unwrap().is_empty());

    // 8. Work Contract contested -> Tier-3 HitL -> Superadmin override
    let ctr: Value = http
        .post(format!("{base}/api/v1/contracts"))
        .header("authorization", &auth)
        .json(&json!({
            "buyer_id": bob_id,
            "seller_id": alice_id,
            "title": "Build SEO Agent",
            "specification": "Deliver tested copy harness",
            "reward_micros": 1_000_000,
            "requires_judge0": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ctr_id = ctr["contract_id"].as_str().unwrap().to_string();

    let sub: Value = http
        .post(format!("{base}/api/v1/contracts/{ctr_id}/submit"))
        .header("authorization", &auth)
        .json(&json!({
            "submitted_artifact_id": "art-sub-1",
            "judge0_passed": false,
            "judge0_summary": "Assertion mismatch",
            "contested": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let case_id = sub["escalated_case"]["case_id"].as_str().unwrap().to_string();

    let hitl = http
        .post(format!("{base}/api/v1/court/cases/{case_id}/hitl-override"))
        .header("authorization", &auth)
        .header("x-zahl-actor", "SUPERADMIN")
        .json(&json!({
            "ruling": "REFUND_ESCROW",
            "rationale": "Test suite failed; refunding buyer."
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(hitl.status(), 200);

    // 9. Restart OCaml `zahl-be-core` and verify WAL durability + automatic Rust reconnect!
    drop(core_proc.take());
    let _ = std::fs::remove_file(&sock);
    let _restarted = spawn_ocaml_core(&sock, &wal);
    wait_for_socket(&sock).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let citizens_after_restart: Value = http
        .get(format!("{base}/api/v1/citizens"))
        .header("authorization", &auth)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(citizens_after_restart["ok"], true);
    assert_eq!(citizens_after_restart["citizens"].as_array().unwrap().len(), 3);

    // Cleanup temp test artifacts
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_file(&wal);
    let _ = std::fs::remove_dir_all(&blob_root);
}

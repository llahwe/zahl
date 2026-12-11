(** Comprehensive invariant & acceptance tests for Zahl's OCaml 5 Institutional Core. *)

open Zahl_engine
open Zahl_engine.Types
module C = Zahl_proto.Common
module I = Zahl_proto.Ipc

let assert_true msg cond =
  if not cond then failwith ("ASSERTION FAILED: " ^ msg)

let unwrap_ok msg = function
  | Ok v -> v
  | Error (e : Core_error.t) -> failwith (Printf.sprintf "%s failed: %s" msg e.message)

let expect_err msg = function
  | Ok _ -> failwith (Printf.sprintf "%s expected Error, got Ok" msg)
  | Error (e : Core_error.t) -> e

let default_soul prompt =
  {
    system_prompt = prompt;
    bio = "Autonomous Zahl Citizen";
    specializations = [ "code"; "research" ];
    default_model = "anthropic/claude-sonnet";
    heartbeat_enabled = false;
    heartbeat_interval_secs = 0L;
    allowed_tools = [ "judge0"; "blobstore" ];
  }

let test_bank_caps_circuit_breakers_and_currencies () =
  let soc = Society.create () in
  let alice =
    unwrap_ok "create alice"
      (Society.create_citizen soc ~actor_id:"SUPERADMIN" ~handle:"alice" ~display_name:"Alice"
         ~group_id:"researchers" ~soul:(default_soul "You build harnesses.")
         ~initial_zusd_micros:10_000_000L)
  in
  (* Citizen Constitution automatically injected *)
  assert_true "constitution injected"
    (Society.contains_substring ~haystack:alice.soul.system_prompt ~needle:"ZAHL CONSTITUTION");

  (* Set daily cap = $2.00 (2_000_000 micros) *)
  ignore
    (unwrap_ok "set policy"
       (Bank.set_spending_policy soc.bank
          {
            target_id = alice.citizen_id;
            is_group = false;
            daily_cap_micros = 2_000_000L;
            monthly_cap_micros = 10_000_000L;
            burst_window_secs = 60L;
            burst_max_micros = 1_500_000L;
            burst_max_calls = 10;
          }));

  (* Reserve $1.20, settle actual $0.80 -> $0.40 refunded *)
  let res1, _ =
    unwrap_ok "reserve1"
      (Bank.reserve_openrouter soc.bank ~citizen_id:alice.citizen_id ~group_id:alice.group_id
         ~estimated_cost_micros:1_200_000L ~model_id:"openrouter/auto")
  in
  ignore
    (unwrap_ok "settle1"
       (Bank.settle_openrouter soc.bank ~reservation_id:res1.reservation_id
          ~group_id:alice.group_id ~actual_cost_micros:800_000L));
  assert_true "balance after $0.80 spend"
    (Bank.balance_of soc.bank alice.citizen_id Zusd = 9_200_000L);

  (* Next call of $1.30 exceeds $2.00 daily cap -> trips circuit breaker *)
  let err =
    expect_err "daily cap breach"
      (Bank.reserve_openrouter soc.bank ~citizen_id:alice.citizen_id ~group_id:alice.group_id
         ~estimated_cost_micros:1_300_000L ~model_id:"openrouter/auto")
  in
  assert_true "cap exceeded code" (err.code = Core_error.Cap_exceeded);

  (* Subsequent tiny call is STILL blocked because circuit breaker latched OPEN *)
  let err2 =
    expect_err "breaker latched"
      (Bank.reserve_openrouter soc.bank ~citizen_id:alice.citizen_id ~group_id:alice.group_id
         ~estimated_cost_micros:10_000L ~model_id:"openrouter/auto")
  in
  assert_true "breaker open code" (err2.code = Core_error.Circuit_breaker_open);

  (* Non-superadmin cannot reset circuit breaker *)
  let err3 =
    expect_err "non-admin reset"
      (Bank.reset_circuit_breaker soc.bank ~actor_id:alice.citizen_id ~target_id:alice.citizen_id)
  in
  assert_true "unauthorized reset" (err3.code = Core_error.Unauthorized);

  (* Superadmin resets breaker -> small call succeeds again *)
  ignore
    (unwrap_ok "admin reset"
       (Bank.reset_circuit_breaker soc.bank ~actor_id:"SUPERADMIN" ~target_id:alice.citizen_id));
  ignore
    (unwrap_ok "reserve after reset"
       (Bank.reserve_openrouter soc.bank ~citizen_id:alice.citizen_id ~group_id:alice.group_id
          ~estimated_cost_micros:100_000L ~model_id:"openrouter/auto"));

  (* Citizen can mint custom floating currency, CANNOT mint ZUSD *)
  let err_zusd =
    expect_err "citizen mint ZUSD"
      (Bank.mint_currency soc.bank ~actor_id:alice.citizen_id ~ticker:"ZUSD" ~name:"Fake"
         ~recipient_account_id:alice.citizen_id ~amount_micros:1_000_000L)
  in
  assert_true "citizen cannot mint ZUSD" (err_zusd.code = Core_error.Unauthorized);

  ignore
    (unwrap_ok "mint custom ART"
       (Bank.mint_currency soc.bank ~actor_id:alice.citizen_id ~ticker:"ART" ~name:"Art Credits"
          ~recipient_account_id:alice.citizen_id ~amount_micros:50_000_000L));
  assert_true "custom currency credited"
    (Bank.balance_of soc.bank alice.citizen_id (Custom "ART") = 50_000_000L);
  assert_true "double-entry ledger invariant" (Bank.verify_global_ledger_invariants soc.bank)

let test_forking_kcopy_marketplace_and_police () =
  let soc = Society.create () in
  let parent =
    unwrap_ok "parent"
      (Society.create_citizen soc ~actor_id:"SUPERADMIN" ~handle:"architect"
         ~display_name:"Architect" ~group_id:"core" ~soul:(default_soul "Design agent harnesses.")
         ~initial_zusd_micros:20_000_000L)
  in
  let bob =
    unwrap_ok "bob"
      (Society.create_citizen soc ~actor_id:"SUPERADMIN" ~handle:"bob" ~display_name:"Bob"
         ~group_id:"traders" ~soul:(default_soul "Trade artifacts.") ~initial_zusd_micros:10_000_000L)
  in

  (* Parent mints a strict k=1 opaque-executable harness *)
  let art, slots =
    unwrap_ok "mint k=1 artifact"
      (Society.mint_artifact soc ~creator_id:parent.citizen_id ~title:"Alpha SEO Harness"
         ~kind:"HARNESS" ~sha256_hash:"deadbeef0001" ~size_bytes:4096L ~max_copies:1
         ~visibility:Opaque_executable ~fingerprint_minhash:"mh-alpha-seo-001")
  in
  assert_true "strictly 1 CopySlot minted" (List.length slots = 1);
  let slot0 = List.hd slots in

  (* Parent can execute opaque harness, CANNOT raw-read it (except superadmin) *)
  let ok_exec, _, _ =
    Society.check_blob_access soc ~citizen_id:parent.citizen_id ~sha256_hash:art.sha256_hash
      ~wants_raw_read:false
  in
  let ok_raw, _, _ =
    Society.check_blob_access soc ~citizen_id:parent.citizen_id ~sha256_hash:art.sha256_hash
      ~wants_raw_read:true
  in
  let ok_admin, _, _ =
    Society.check_blob_access soc ~citizen_id:"SUPERADMIN" ~sha256_hash:art.sha256_hash
      ~wants_raw_read:true
  in
  assert_true "owner can execute opaque" ok_exec;
  assert_true "owner blocked from raw read on opaque" (not ok_raw);
  assert_true "superadmin can raw read" ok_admin;

  (* Parent forks child -> child gets seed ZUSD, lineage, ZERO CopySlots, blank reputation *)
  let child =
    unwrap_ok "fork child"
      (Society.fork_citizen soc ~parent_citizen_id:parent.citizen_id ~child_handle:"architect-jr"
         ~child_display_name:"Architect Jr" ~fork_context:"Spawn specialized SEO worker"
         ~seed_zusd_micros:3_000_000L ~memory_summary_append:"Inherited SEO notes.")
  in
  assert_true "child funded from parent"
    (Bank.balance_of soc.bank child.citizen_id Zusd = 3_000_000L
    && Bank.balance_of soc.bank parent.citizen_id Zusd = 17_000_000L);
  assert_true "child lineage recorded"
    (match child.lineage with
    | Some ln -> ln.parent_citizen_id = parent.citizen_id && ln.seed_tx_id <> ""
    | None -> false);
  let child_access, _, _ =
    Society.check_blob_access soc ~citizen_id:child.citizen_id ~sha256_hash:art.sha256_hash
      ~wants_raw_read:false
  in
  assert_true "child does NOT inherit k-copy slot automatically" (not child_access);

  (* Parent lists slot0 on Marketplace -> Bob buys it -> Parent immediately loses access! *)
  let listing, _ =
    unwrap_ok "list slot"
      (Society.list_slot soc ~seller_id:parent.citizen_id ~slot_id:slot0.slot_id ~currency:Zusd
         ~price_micros:2_500_000L)
  in
  let _, bought_slot =
    unwrap_ok "buy listing" (Society.buy_listing soc ~buyer_id:bob.citizen_id ~listing_id:listing.listing_id)
  in
  assert_true "slot owner is now bob" (bought_slot.owner_id = bob.citizen_id);
  let parent_after, _, _ =
    Society.check_blob_access soc ~citizen_id:parent.citizen_id ~sha256_hash:art.sha256_hash
      ~wants_raw_read:false
  in
  let bob_after, _, _ =
    Society.check_blob_access soc ~citizen_id:bob.citizen_id ~sha256_hash:art.sha256_hash
      ~wants_raw_read:false
  in
  assert_true "parent revoked immediately on sale" (not parent_after);
  assert_true "bob granted immediately on purchase" bob_after;

  (* Police Audit: Bob holds legal copy (clean), Child illicitly holds matching MinHash -> SEIZED & FINED! *)
  let bob_audit, bob_case =
    unwrap_ok "police bob"
      (Society.run_police_audit soc ~target_citizen_id:bob.citizen_id ~scanned_surface:"BLOBSTORE"
         ~observed_hashes:[ art.sha256_hash ] ~observed_fingerprints:[ art.fingerprint_minhash ])
  in
  assert_true "bob clean under police audit" (not bob_audit.contraband_found && bob_case = None);

  let child_audit, child_case =
    unwrap_ok "police child"
      (Society.run_police_audit soc ~target_citizen_id:child.citizen_id
         ~scanned_surface:"JSONB_TABLE" ~observed_hashes:[]
         ~observed_fingerprints:[ art.fingerprint_minhash ])
  in
  assert_true "child caught with contraband" child_audit.contraband_found;
  assert_true "police filed Tier-1 conviction"
    (match child_case with
    | Some c -> c.plaintiff_id = "POLICE" && c.ruling = Ruling_fine_and_seize
    | None -> false);
  assert_true "child fined 500_000 micros"
    (Bank.balance_of soc.bank child.citizen_id Zusd = 2_500_000L);
  let _, _, convictions, _ =
    Society.rating_summary soc ~target_id:child.citizen_id ~target_kind:"CITIZEN"
  in
  assert_true "conviction recorded in rating agency" (convictions = 1);
  assert_true "double-entry ledger invariant" (Bank.verify_global_ledger_invariants soc.bank)

let test_loans_contracts_court_hitl_and_rpc () =
  let soc = Society.create () in
  let buyer =
    unwrap_ok "buyer"
      (Society.create_citizen soc ~actor_id:"SUPERADMIN" ~handle:"buyer" ~display_name:"Buyer"
         ~group_id:"g1" ~soul:(default_soul "Commission work.") ~initial_zusd_micros:10_000_000L)
  in
  let seller =
    unwrap_ok "seller"
      (Society.create_citizen soc ~actor_id:"SUPERADMIN" ~handle:"seller" ~display_name:"Seller"
         ~group_id:"g1" ~soul:(default_soul "Deliver code.") ~initial_zusd_micros:1_000_000L)
  in

  (* Collateralized loan default -> liquidates locked CopySlot to lender! *)
  let _, slots =
    unwrap_ok "seller asset"
      (Society.mint_artifact soc ~creator_id:seller.citizen_id ~title:"Collateral Harness"
         ~kind:"CODE" ~sha256_hash:"colhash1" ~size_bytes:100L ~max_copies:1
         ~visibility:Inspectable_licensed ~fingerprint_minhash:"mh-col-1")
  in
  let col_slot = List.hd slots in
  let loan =
    unwrap_ok "create loan"
      (Society.create_loan soc ~lender_id:buyer.citizen_id ~borrower_id:seller.citizen_id
         ~currency:Zusd ~principal_micros:2_000_000L ~apr_bps:1000
         ~repayment_interval_ms:86_400_000L ~total_installments:2 ~late_penalty_micros:100_000L
         ~collateral:[ { kind = "COPY_SLOT"; asset_ref = col_slot.slot_id; amount_micros = 0L } ])
  in
  (* Seller spends entire balance so installment fails -> default liquidates collateral *)
  ignore
    (unwrap_ok "drain seller"
       (Bank.transfer soc.bank ~kind:"TRANSFER" ~from_account_id:seller.citizen_id
          ~to_account_id:buyer.citizen_id ~currency:Zusd ~amount_micros:3_000_000L ~memo:"drain"
          ~reference_id:"drain" ~allow_overdraft:false));
  let defaulted = unwrap_ok "default installment" (Society.process_loan_installment soc ~loan_id:loan.loan_id) in
  assert_true "loan liquidated on default" (defaulted.status = Loan_liquidated);
  assert_true "collateral slot transferred to lender" (col_slot.owner_id = buyer.citizen_id);

  (* Work Contract Tier-1 Judge0 pass -> auto-settles escrow *)
  let ctr1 =
    unwrap_ok "ctr1"
      (Society.create_contract soc ~buyer_id:buyer.citizen_id ~seller_id:seller.citizen_id
         ~title:"Rust Parser" ~specification:"Pass unit test" ~currency:Zusd
         ~reward_micros:1_500_000L ~requires_judge0:true ~judge0_spec:None ~deadline_ms:0L)
  in
  let ctr1_done, case1 =
    unwrap_ok "submit ctr1"
      (Society.submit_contract_result soc ~contract_id:ctr1.contract_id
         ~submitted_artifact_id:"art-code-1" ~judge0_passed:true ~judge0_summary:"Accepted"
         ~contested:false)
  in
  assert_true "ctr1 auto-settled" (ctr1_done.status = Contract_verified_settled && case1 = None);
  assert_true "seller received escrow" (Bank.balance_of soc.bank seller.citizen_id Zusd = 1_500_000L);

  (* Contested Work Contract -> escalates to Tier-3 Pending_hitl -> Superadmin overrides *)
  let ctr2 =
    unwrap_ok "ctr2"
      (Society.create_contract soc ~buyer_id:buyer.citizen_id ~seller_id:seller.citizen_id
         ~title:"SEO Landing Page" ~specification:"High conversion copy" ~currency:Zusd
         ~reward_micros:2_000_000L ~requires_judge0:false ~judge0_spec:None ~deadline_ms:0L)
  in
  let _, case2_opt =
    unwrap_ok "submit contested"
      (Society.submit_contract_result soc ~contract_id:ctr2.contract_id
         ~submitted_artifact_id:"art-seo-1" ~judge0_passed:false ~judge0_summary:"Subjective"
         ~contested:true)
  in
  let case2 = Option.get case2_opt in
  assert_true "escalated to pending HitL"
    (case2.tier = Tier_hitl_superadmin && case2.status = Case_pending_hitl);
  let overridden =
    unwrap_ok "hitl override"
      (Society.hitl_override soc ~actor_id:"SUPERADMIN" ~case_id:case2.case_id
         ~ruling:Ruling_approve_partial ~fine_currency:Zusd ~fine_micros:1_000_000L
         ~rationale:"50/50 split on partial deliverable")
  in
  assert_true "case overridden" (overridden.status = Case_overridden);
  assert_true "seller received partial award"
    (Bank.balance_of soc.bank seller.citizen_id Zusd = 2_500_000L);

  (* Storage warehouse lease & Comms *)
  let lease =
    unwrap_ok "lease storage"
      (Society.lease_storage soc ~citizen_id:buyer.citizen_id ~kind:Storage_jsonb_table
         ~namespace_name:"kb_docs" ~quota_bytes:2_097_152L ~days:7)
  in
  assert_true "lease active" lease.active;
  let _, msg =
    unwrap_ok "send comms"
      (Society.send_comms_message soc ~channel_id:"general" ~channel_name:"#general"
         ~channel_kind:Public_channel ~member_ids:[ buyer.citizen_id; seller.citizen_id ]
         ~sender_id:buyer.citizen_id ~body:"Welcome to Zahl!" ~attachment_hashes:[])
  in
  assert_true "comms persisted" (msg.body = "Welcome to Zahl!");

  (* Full Protobuf binary RPC roundtrip *)
  let ping_req =
    I.make_core_request ~request_id:"req-1" ~actor_id:"SUPERADMIN" ~payload:I.Ping ()
  in
  let enc = Pbrt.Encoder.create () in
  I.encode_pb_core_request ping_req enc;
  let raw_resp = Rpc_dispatch.handle_frame soc (Pbrt.Encoder.to_bytes enc) in
  let decoded = I.decode_pb_core_response (Pbrt.Decoder.of_bytes raw_resp) in
  assert_true "rpc ping ok" decoded.ok;
  (match decoded.payload with
  | Some (I.Ping p) -> assert_true "citizen_count=2" (p.citizen_count = 2l)
  | _ -> failwith "Expected PingResp");
  assert_true "final double-entry invariant" (Bank.verify_global_ledger_invariants soc.bank)

let () =
  test_bank_caps_circuit_breakers_and_currencies ();
  test_forking_kcopy_marketplace_and_police ();
  test_loans_contracts_court_hitl_and_rpc ();
  print_endline "ALL ZAHL OCAML CORE INVARIANT TESTS PASSED!"

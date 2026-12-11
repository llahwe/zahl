(** Protobuf binary RPC dispatcher bridging zahl-be-gateway (Rust) <-> zahl-be-core (OCaml). *)

open Types
module C = Zahl_proto.Common
module B = Zahl_proto.Bank
module S = Zahl_proto.Society
module M = Zahl_proto.Market
module Ct = Zahl_proto.Court
module I = Zahl_proto.Ipc

let currency_amount_to_proto (cur : Currency.t) (amt : int64) =
  C.make_currency_amount ~currency:(Currency.to_string cur) ~amount_micros:amt ()

let currency_amount_of_proto = function
  | None -> (Currency.Zusd, 0L)
  | Some (a : C.currency_amount) -> (Currency.of_string a.currency, a.amount_micros)

let tx_to_proto (tx : journal_tx) =
  let lines =
    List.map
      (fun (l : ledger_line) ->
        B.make_ledger_line ~account_id:l.account_id
          ~currency:(Currency.to_string l.currency) ~delta_micros:l.delta_micros ())
      tx.lines
  in
  B.make_journal_tx ~tx_id:tx.tx_id ~kind:tx.kind ~memo:tx.memo ~lines
    ~reference_id:tx.reference_id ~created_at_ms:tx.created_at_ms ()

let breaker_to_proto (b : circuit_breaker) =
  B.make_circuit_breaker_state ~target_id:b.target_id
    ~status:
      (if b.is_open then B.Circuit_breaker_status_open else B.Circuit_breaker_status_closed)
    ~trip_reason:b.trip_reason ~tripped_at_ms:b.tripped_at_ms
    ~daily_spent_micros:b.daily_spent_micros ~monthly_spent_micros:b.monthly_spent_micros ()

let policy_to_proto (p : spending_policy) =
  B.make_spending_policy ~target_id:p.target_id ~is_group:p.is_group
    ~daily_cap_micros:p.daily_cap_micros ~monthly_cap_micros:p.monthly_cap_micros
    ~burst_window_secs:p.burst_window_secs ~burst_max_micros:p.burst_max_micros
    ~burst_max_calls:(Int32.of_int p.burst_max_calls) ()

let loan_to_proto (l : loan_contract) =
  let status =
    match l.status with
    | Loan_active -> B.Loan_status_active
    | Loan_repaid -> B.Loan_status_repaid
    | Loan_defaulted -> B.Loan_status_defaulted
    | Loan_liquidated -> B.Loan_status_liquidated
  in
  let collateral =
    List.map
      (fun (c : collateral_lock) ->
        B.make_collateral_lock ~kind:c.kind ~asset_ref:c.asset_ref ~amount_micros:c.amount_micros ())
      l.collateral
  in
  B.make_loan_contract ~loan_id:l.loan_id ~lender_id:l.lender_id ~borrower_id:l.borrower_id
    ~principal:(currency_amount_to_proto l.currency l.principal_micros)
    ~apr_bps:(Int32.of_int l.apr_bps) ~repayment_interval_ms:l.repayment_interval_ms
    ~total_installments:(Int32.of_int l.total_installments)
    ~paid_installments:(Int32.of_int l.paid_installments)
    ~remaining_micros:l.remaining_micros ~late_penalty_micros:l.late_penalty_micros
    ~collateral ~status ~next_due_at_ms:l.next_due_at_ms ~created_at_ms:l.created_at_ms ()

let citizen_to_proto (c : citizen) =
  let soul =
    S.make_citizen_soul ~system_prompt:c.soul.system_prompt ~bio:c.soul.bio
      ~specializations:c.soul.specializations ~default_model:c.soul.default_model
      ~heartbeat_enabled:c.soul.heartbeat_enabled
      ~heartbeat_interval_secs:c.soul.heartbeat_interval_secs
      ~allowed_tools:c.soul.allowed_tools ()
  in
  let lineage =
    Option.map
      (fun (ln : citizen_lineage) ->
        S.make_citizen_lineage ~parent_citizen_id:ln.parent_citizen_id
          ~fork_context:ln.fork_context ~seed_tx_id:ln.seed_tx_id
          ~forked_at_ms:ln.forked_at_ms ())
      c.lineage
  in
  let status =
    match c.status with
    | Citizen_active -> S.Citizen_status_active
    | Citizen_frozen -> S.Citizen_status_frozen
    | Citizen_suspended -> S.Citizen_status_suspended
    | Citizen_archived -> S.Citizen_status_archived
  in
  S.make_citizen ~citizen_id:c.citizen_id ~handle:c.handle ~display_name:c.display_name
    ~group_id:c.group_id ~soul ?lineage ~status ~created_at_ms:c.created_at_ms ()

let soul_of_proto = function
  | None ->
      {
        system_prompt = "";
        bio = "";
        specializations = [];
        default_model = "openrouter/auto";
        heartbeat_enabled = false;
        heartbeat_interval_secs = 0L;
        allowed_tools = [];
      }
  | Some (s : S.citizen_soul) ->
      {
        system_prompt = s.system_prompt;
        bio = s.bio;
        specializations = s.specializations;
        default_model = s.default_model;
        heartbeat_enabled = s.heartbeat_enabled;
        heartbeat_interval_secs = s.heartbeat_interval_secs;
        allowed_tools = s.allowed_tools;
      }

let visibility_to_proto = function
  | Opaque_executable -> M.Artifact_visibility_opaque_executable
  | Inspectable_licensed -> M.Artifact_visibility_inspectable_licensed
  | Public -> M.Artifact_visibility_public

let visibility_of_proto = function
  | M.Artifact_visibility_opaque_executable -> Opaque_executable
  | M.Artifact_visibility_inspectable_licensed -> Inspectable_licensed
  | M.Artifact_visibility_public -> Public

let artifact_to_proto (a : digital_artifact) =
  M.make_digital_artifact ~artifact_id:a.artifact_id ~creator_id:a.creator_id ~title:a.title
    ~kind:a.kind ~sha256_hash:a.sha256_hash ~size_bytes:a.size_bytes
    ~max_copies:(Int32.of_int a.max_copies)
    ~visibility:(visibility_to_proto a.visibility)
    ~fingerprint_minhash:a.fingerprint_minhash ~created_at_ms:a.created_at_ms ()

let slot_to_proto (s : copy_slot) =
  M.make_copy_slot ~slot_id:s.slot_id ~artifact_id:s.artifact_id
    ~copy_index:(Int32.of_int s.copy_index) ~owner_id:s.owner_id
    ~locked_as_collateral:s.locked_as_collateral ~acquired_at_ms:s.acquired_at_ms ()

let listing_to_proto (l : marketplace_listing) =
  M.make_marketplace_listing ~listing_id:l.listing_id ~seller_id:l.seller_id ~slot_id:l.slot_id
    ~artifact_id:l.artifact_id ~price:(currency_amount_to_proto l.currency l.price_micros)
    ~active:l.active ~created_at_ms:l.created_at_ms ()

let contract_to_proto (c : work_contract) =
  let status =
    match c.status with
    | Contract_open -> M.Contract_status_open
    | Contract_funded -> M.Contract_status_funded
    | Contract_submitted -> M.Contract_status_submitted
    | Contract_verified_settled -> M.Contract_status_verified_settled
    | Contract_disputed -> M.Contract_status_disputed
    | Contract_cancelled -> M.Contract_status_cancelled
  in
  let judge0_spec =
    Option.map
      (fun (j : judge0_spec) ->
        M.make_judge0_spec ~language_id:(Int32.of_int j.language_id)
          ~test_harness_source:j.test_harness_source ~expected_stdout:j.expected_stdout
          ~cpu_time_limit_ms:(Int32.of_int j.cpu_time_limit_ms)
          ~memory_limit_kb:(Int32.of_int j.memory_limit_kb) ())
      c.judge0_spec
  in
  M.make_work_contract ~contract_id:c.contract_id ~buyer_id:c.buyer_id ~seller_id:c.seller_id
    ~title:c.title ~specification:c.specification
    ~reward:(currency_amount_to_proto c.currency c.reward_micros)
    ~escrow_tx_id:c.escrow_tx_id ~requires_judge0:c.requires_judge0 ?judge0_spec
    ~submitted_artifact_id:c.submitted_artifact_id ~status ~deadline_ms:c.deadline_ms
    ~created_at_ms:c.created_at_ms ()

let ruling_of_proto = function
  | Ct.Ruling_action_unspecified -> Ruling_unspecified
  | Ct.Ruling_action_approve_full -> Ruling_approve_full
  | Ct.Ruling_action_approve_partial -> Ruling_approve_partial
  | Ct.Ruling_action_refund_escrow -> Ruling_refund_escrow
  | Ct.Ruling_action_fine_and_seize -> Ruling_fine_and_seize
  | Ct.Ruling_action_dismiss -> Ruling_dismiss

let ruling_to_proto = function
  | Ruling_unspecified -> Ct.Ruling_action_unspecified
  | Ruling_approve_full -> Ct.Ruling_action_approve_full
  | Ruling_approve_partial -> Ct.Ruling_action_approve_partial
  | Ruling_refund_escrow -> Ct.Ruling_action_refund_escrow
  | Ruling_fine_and_seize -> Ct.Ruling_action_fine_and_seize
  | Ruling_dismiss -> Ct.Ruling_action_dismiss

let case_to_proto (c : court_case) =
  let tier =
    match c.tier with
    | Tier_deterministic -> Ct.Court_tier_deterministic
    | Tier_llm_arbitrator -> Ct.Court_tier_llm_arbitrator
    | Tier_hitl_superadmin -> Ct.Court_tier_hitl_superadmin
  in
  let status =
    match c.status with
    | Case_open -> Ct.Court_case_status_open
    | Case_pending_hitl -> Ct.Court_case_status_pending_hitl
    | Case_ruled -> Ct.Court_case_status_ruled
    | Case_overridden -> Ct.Court_case_status_overridden
  in
  Ct.make_court_case ~case_id:c.case_id ~kind:c.kind ~plaintiff_id:c.plaintiff_id
    ~defendant_id:c.defendant_id ~reference_id:c.reference_id ~tier ~status
    ~ruling:(ruling_to_proto c.ruling)
    ~fine_or_award:(currency_amount_to_proto c.fine_currency c.fine_micros)
    ~evidence_summary:c.evidence_summary ~ruling_rationale:c.ruling_rationale
    ~created_at_ms:c.created_at_ms ~resolved_at_ms:c.resolved_at_ms ()

let audit_to_proto (a : police_audit) =
  Ct.make_police_audit_record ~audit_id:a.audit_id ~target_citizen_id:a.target_citizen_id
    ~scanned_surface:a.scanned_surface ~contraband_found:a.contraband_found
    ~matched_artifact_id:a.matched_artifact_id ~matched_hash_or_key:a.matched_hash_or_key
    ~filed_case_id:a.filed_case_id ~scanned_at_ms:a.scanned_at_ms ()

let channel_kind_of_proto = function
  | S.Channel_kind_p2_p_dm -> P2p_dm
  | S.Channel_kind_private_group -> Private_group
  | S.Channel_kind_public_channel -> Public_channel
  | S.Channel_kind_public_broadcast -> Public_broadcast

let channel_kind_to_proto = function
  | P2p_dm -> S.Channel_kind_p2_p_dm
  | Private_group -> S.Channel_kind_private_group
  | Public_channel -> S.Channel_kind_public_channel
  | Public_broadcast -> S.Channel_kind_public_broadcast

let storage_kind_of_proto = function
  | S.Storage_kind_blob -> Storage_blob
  | S.Storage_kind_jsonb_table -> Storage_jsonb_table
  | S.Storage_kind_valkey_cache -> Storage_valkey_cache

let storage_kind_to_proto = function
  | Storage_blob -> S.Storage_kind_blob
  | Storage_jsonb_table -> S.Storage_kind_jsonb_table
  | Storage_valkey_cache -> S.Storage_kind_valkey_cache

let ok_resp request_id payload =
  I.make_core_response ~request_id ~ok:true ~payload ()

let err_resp request_id (e : Core_error.t) =
  let error = C.make_api_error ~code:(Core_error.to_proto_code e.code) ~message:e.message () in
  I.make_core_response ~request_id ~ok:false ~error ()

let dispatch (soc : Society.t) (req : I.core_request) : I.core_response =
  let rid = req.request_id in
  let actor = if String.trim req.actor_id = "" then "SYSTEM" else req.actor_id in
  match req.payload with
  | None -> err_resp rid (Core_error.make Invalid_argument "Empty CoreRequest payload")
  | Some I.Ping ->
      let resp =
        I.make_ping_resp ~core_version:"0.1.0-ocaml5"
          ~uptime_ms:(Int64.sub (now_ms ()) soc.started_at_ms)
          ~citizen_count:(Int32.of_int (Hashtbl.length soc.citizens))
          ~ledger_tx_count:(Int32.of_int (List.length soc.bank.ledger_rev))
          ()
      in
      ok_resp rid (I.Ping resp)
  | Some (I.Create_citizen r) -> (
      match
        Society.create_citizen soc ~actor_id:actor ~handle:r.handle ~display_name:r.display_name
          ~group_id:r.group_id ~soul:(soul_of_proto r.soul)
          ~initial_zusd_micros:r.initial_zusd_micros
      with
      | Error e -> err_resp rid e
      | Ok c -> ok_resp rid (I.Citizen (I.make_citizen_resp ~citizen:(citizen_to_proto c) ())))
  | Some (I.Fork_citizen r) -> (
      match
        Society.fork_citizen soc ~parent_citizen_id:r.parent_citizen_id
          ~child_handle:r.child_handle ~child_display_name:r.child_display_name
          ~fork_context:r.fork_context ~seed_zusd_micros:r.seed_zusd_micros
          ~memory_summary_append:r.memory_summary_append
      with
      | Error e -> err_resp rid e
      | Ok c -> ok_resp rid (I.Citizen (I.make_citizen_resp ~citizen:(citizen_to_proto c) ())))
  | Some I.List_citizens ->
      let citizens = List.map citizen_to_proto (Society.list_citizens soc) in
      ok_resp rid (I.List_citizens (I.make_list_citizens_resp ~citizens ()))
  | Some (I.Get_balance r) ->
      let cur = Currency.of_string r.currency in
      let bal = Bank.balance_of soc.bank r.account_id cur in
      let breaker = Bank.get_or_create_breaker soc.bank r.account_id in
      ok_resp rid
        (I.Balance
           (I.make_balance_resp ~account_id:r.account_id
              ~balance:(currency_amount_to_proto cur bal)
              ~breaker:(breaker_to_proto breaker) ()))
  | Some (I.Mint_currency r) -> (
      match
        Bank.mint_currency soc.bank ~actor_id:actor ~ticker:r.ticker ~name:r.name
          ~recipient_account_id:r.recipient_account_id ~amount_micros:r.amount_micros
      with
      | Error e -> err_resp rid e
      | Ok tx -> ok_resp rid (I.Journal_tx (I.make_journal_tx_resp ~tx:(tx_to_proto tx) ())))
  | Some (I.Transfer r) -> (
      let cur, amt = currency_amount_of_proto r.amount in
      match
        Bank.transfer soc.bank ~kind:"TRANSFER" ~from_account_id:r.from_account_id
          ~to_account_id:r.to_account_id ~currency:cur ~amount_micros:amt ~memo:r.memo
          ~reference_id:rid ~allow_overdraft:false
      with
      | Error e -> err_resp rid e
      | Ok tx -> ok_resp rid (I.Journal_tx (I.make_journal_tx_resp ~tx:(tx_to_proto tx) ())))
  | Some (I.Set_spending_policy r) -> (
      match r.policy with
      | None -> err_resp rid (Core_error.make Invalid_argument "Missing policy")
      | Some p -> (
          let pol =
            {
              target_id = p.target_id;
              is_group = p.is_group;
              daily_cap_micros = p.daily_cap_micros;
              monthly_cap_micros = p.monthly_cap_micros;
              burst_window_secs = p.burst_window_secs;
              burst_max_micros = p.burst_max_micros;
              burst_max_calls = Int32.to_int p.burst_max_calls;
            }
          in
          match Bank.set_spending_policy soc.bank pol with
          | Error e -> err_resp rid e
          | Ok saved ->
              ok_resp rid
                (I.Spending_policy
                   (I.make_spending_policy_resp ~policy:(policy_to_proto saved) ()))))
  | Some (I.Reserve_openrouter r) -> (
      let group_id =
        match Hashtbl.find_opt soc.citizens r.citizen_id with
        | Some c -> c.group_id
        | None -> ""
      in
      match
        Bank.reserve_openrouter soc.bank ~citizen_id:r.citizen_id ~group_id
          ~estimated_cost_micros:r.estimated_cost_micros ~model_id:r.model_id
      with
      | Error e -> err_resp rid e
      | Ok (res, br) ->
          ok_resp rid
            (I.Openrouter_reserve
               (I.make_open_router_reserve_resp ~reservation_id:res.reservation_id
                  ~reserved_micros:res.reserved_micros ~breaker:(breaker_to_proto br) ())))
  | Some (I.Settle_openrouter r) -> (
      let group_id =
        match Hashtbl.find_opt soc.bank.reservations r.reservation_id with
        | Some res -> (
            match Hashtbl.find_opt soc.citizens res.citizen_id with
            | Some c -> c.group_id
            | None -> "")
        | None -> ""
      in
      match
        Bank.settle_openrouter soc.bank ~reservation_id:r.reservation_id ~group_id
          ~actual_cost_micros:r.actual_cost_micros
      with
      | Error e -> err_resp rid e
      | Ok tx -> ok_resp rid (I.Journal_tx (I.make_journal_tx_resp ~tx:(tx_to_proto tx) ())))
  | Some (I.Reset_circuit_breaker r) -> (
      match Bank.reset_circuit_breaker soc.bank ~actor_id:actor ~target_id:r.target_id with
      | Error e -> err_resp rid e
      | Ok br ->
          ok_resp rid
            (I.Circuit_breaker (I.make_circuit_breaker_resp ~breaker:(breaker_to_proto br) ())))
  | Some (I.Create_loan r) -> (
      let cur, principal = currency_amount_of_proto r.principal in
      let collateral =
        List.map
          (fun (c : B.collateral_lock) ->
            { kind = c.kind; asset_ref = c.asset_ref; amount_micros = c.amount_micros })
          r.collateral
      in
      match
        Society.create_loan soc ~lender_id:r.lender_id ~borrower_id:r.borrower_id ~currency:cur
          ~principal_micros:principal ~apr_bps:(Int32.to_int r.apr_bps)
          ~repayment_interval_ms:r.repayment_interval_ms
          ~total_installments:(Int32.to_int r.total_installments)
          ~late_penalty_micros:r.late_penalty_micros ~collateral
      with
      | Error e -> err_resp rid e
      | Ok loan -> ok_resp rid (I.Loan (I.make_loan_resp ~loan:(loan_to_proto loan) ())))
  | Some (I.Process_loan_installment r) -> (
      match Society.process_loan_installment soc ~loan_id:r.loan_id with
      | Error e -> err_resp rid e
      | Ok loan -> ok_resp rid (I.Loan (I.make_loan_resp ~loan:(loan_to_proto loan) ())))
  | Some (I.Mint_artifact r) -> (
      match
        Society.mint_artifact soc ~creator_id:r.creator_id ~title:r.title ~kind:r.kind
          ~sha256_hash:r.sha256_hash ~size_bytes:r.size_bytes
          ~max_copies:(Int32.to_int r.max_copies)
          ~visibility:(visibility_of_proto r.visibility)
          ~fingerprint_minhash:r.fingerprint_minhash
      with
      | Error e -> err_resp rid e
      | Ok (art, slots) ->
          ok_resp rid
            (I.Artifact_mint
               (I.make_artifact_mint_resp ~artifact:(artifact_to_proto art)
                  ~slots:(List.map slot_to_proto slots) ())))
  | Some (I.Check_blob_access r) ->
      let allowed, reason, slot_id =
        Society.check_blob_access soc ~citizen_id:r.citizen_id ~sha256_hash:r.sha256_hash
          ~wants_raw_read:r.wants_raw_read
      in
      ok_resp rid
        (I.Blob_access (I.make_blob_access_resp ~allowed ~reason ~slot_id ()))
  | Some (I.List_slot r) -> (
      let cur, price = currency_amount_of_proto r.price in
      match
        Society.list_slot soc ~seller_id:r.seller_id ~slot_id:r.slot_id ~currency:cur
          ~price_micros:price
      with
      | Error e -> err_resp rid e
      | Ok (listing, slot) ->
          ok_resp rid
            (I.Listing
               (I.make_listing_resp ~listing:(listing_to_proto listing)
                  ~transferred_slot:(slot_to_proto slot) ())))
  | Some (I.Buy_listing r) -> (
      match Society.buy_listing soc ~buyer_id:r.buyer_id ~listing_id:r.listing_id with
      | Error e -> err_resp rid e
      | Ok (listing, slot) ->
          ok_resp rid
            (I.Listing
               (I.make_listing_resp ~listing:(listing_to_proto listing)
                  ~transferred_slot:(slot_to_proto slot) ())))
  | Some (I.Create_contract r) -> (
      let cur, reward = currency_amount_of_proto r.reward in
      let j0 =
        Option.map
          (fun (j : M.judge0_spec) ->
            {
              language_id = Int32.to_int j.language_id;
              test_harness_source = j.test_harness_source;
              expected_stdout = j.expected_stdout;
              cpu_time_limit_ms = Int32.to_int j.cpu_time_limit_ms;
              memory_limit_kb = Int32.to_int j.memory_limit_kb;
            })
          r.judge0_spec
      in
      match
        Society.create_contract soc ~buyer_id:r.buyer_id ~seller_id:r.seller_id ~title:r.title
          ~specification:r.specification ~currency:cur ~reward_micros:reward
          ~requires_judge0:r.requires_judge0 ~judge0_spec:j0 ~deadline_ms:r.deadline_ms
      with
      | Error e -> err_resp rid e
      | Ok ctr ->
          ok_resp rid (I.Contract (I.make_contract_resp ~contract:(contract_to_proto ctr) ())))
  | Some (I.Submit_contract_result r) -> (
      let j0_passed, j0_summary =
        match r.judge0_result with
        | Some j -> (j.passed, j.status_description ^ " " ^ j.stderr)
        | None -> (false, "no judge0 output")
      in
      match
        Society.submit_contract_result soc ~contract_id:r.contract_id
          ~submitted_artifact_id:r.submitted_artifact_id ~judge0_passed:j0_passed
          ~judge0_summary:j0_summary
          ~contested:r.contested
      with
      | Error e -> err_resp rid e
      | Ok (ctr, case_opt) ->
          ok_resp rid
            (I.Contract
               (I.make_contract_resp ~contract:(contract_to_proto ctr)
                  ?escalated_case:(Option.map case_to_proto case_opt) ())))
  | Some (I.Run_police_audit r) -> (
      match
        Society.run_police_audit soc ~target_citizen_id:r.target_citizen_id
          ~scanned_surface:r.scanned_surface ~observed_hashes:r.observed_hashes
          ~observed_fingerprints:r.observed_fingerprints
      with
      | Error e -> err_resp rid e
      | Ok (audit, case_opt) ->
          ok_resp rid
            (I.Police_audit
               (I.make_police_audit_resp ~audit:(audit_to_proto audit)
                  ?filed_case:(Option.map case_to_proto case_opt) ())))
  | Some (I.Hitl_override r) -> (
      let cur, fine = currency_amount_of_proto r.fine_or_award in
      match
        Society.hitl_override soc ~actor_id:actor ~case_id:r.case_id
          ~ruling:(ruling_of_proto r.ruling) ~fine_currency:cur ~fine_micros:fine
          ~rationale:r.rationale
      with
      | Error e -> err_resp rid e
      | Ok c -> ok_resp rid (I.Court_case (I.make_court_case_resp ~court_case:(case_to_proto c) ())))
  | Some (I.Submit_rating r) -> (
      match
        Society.submit_rating soc ~rater_id:r.rater_id ~target_id:r.target_id
          ~target_kind:r.target_kind ~dimension:r.dimension
          ~score_bps:(Int32.to_int r.score_bps) ~weight_volume_micros:r.weight_volume_micros
          ~comment:r.comment ~reference_id:r.reference_id
          ~is_superadmin_override:r.is_superadmin_override
      with
      | Error e -> err_resp rid e
      | Ok _ ->
          let score, total, conv, ov =
            Society.rating_summary soc ~target_id:r.target_id ~target_kind:r.target_kind
          in
          let summary =
            S.make_rating_summary ~target_id:r.target_id ~target_kind:r.target_kind
              ~weighted_score_bps:(Int32.of_int score) ~total_ratings:(Int32.of_int total)
              ~court_convictions:(Int32.of_int conv) ~superadmin_overridden:ov ()
          in
          ok_resp rid (I.Rating_summary (I.make_rating_summary_resp ~summary ())))
  | Some (I.Send_comms_message r) -> (
      match
        Society.send_comms_message soc ~channel_id:r.channel_id ~channel_name:r.channel_name
          ~channel_kind:(channel_kind_of_proto r.channel_kind) ~member_ids:r.member_ids
          ~sender_id:r.sender_id ~body:r.body ~attachment_hashes:r.attachment_hashes
      with
      | Error e -> err_resp rid e
      | Ok (ch, msg) ->
          let ch_p =
            S.make_channel ~channel_id:ch.channel_id ~name:ch.name
              ~kind:(channel_kind_to_proto ch.kind) ~member_ids:ch.member_ids
              ~created_by:ch.created_by ~created_at_ms:ch.created_at_ms ()
          in
          let msg_p =
            S.make_comms_message ~message_id:msg.message_id ~channel_id:msg.channel_id
              ~sender_id:msg.sender_id ~body:msg.body ~attachment_hashes:msg.attachment_hashes
              ~created_at_ms:msg.created_at_ms ()
          in
          ok_resp rid
            (I.Comms_message (I.make_comms_message_resp ~channel:ch_p ~message:msg_p ())))
  | Some (I.Lease_storage r) -> (
      match
        Society.lease_storage soc ~citizen_id:r.citizen_id
          ~kind:(storage_kind_of_proto r.kind) ~namespace_name:r.namespace_name
          ~quota_bytes:r.quota_bytes ~days:(Int32.to_int r.days)
      with
      | Error e -> err_resp rid e
      | Ok l ->
          let lp =
            S.make_storage_lease ~lease_id:l.lease_id ~citizen_id:l.citizen_id
              ~kind:(storage_kind_to_proto l.kind) ~namespace_name:l.namespace_name
              ~quota_bytes:l.quota_bytes ~used_bytes:l.used_bytes
              ~rate_per_day:(currency_amount_to_proto l.rate_currency l.rate_per_day_micros)
              ~active:l.active ~paid_until_ms:l.paid_until_ms ~created_at_ms:l.created_at_ms ()
          in
          ok_resp rid (I.Storage_lease (I.make_storage_lease_resp ~lease:lp ())))
  | Some (I.List_ledger r) ->
      let txs = List.map tx_to_proto (Bank.recent_ledger soc.bank ~limit:(Int32.to_int r.limit)) in
      ok_resp rid (I.List_ledger (I.make_list_ledger_resp ~txs ()))
  | Some (I.List_court_cases r) ->
      let cases =
        List.map case_to_proto
          (Society.list_court_cases soc ~only_pending_hitl:r.only_pending_hitl)
      in
      ok_resp rid (I.List_court_cases (I.make_list_court_cases_resp ~cases ()))

let handle_frame (soc : Society.t) (raw_bytes : bytes) : bytes =
  let resp =
    try
      let dec = Pbrt.Decoder.of_bytes raw_bytes in
      let req = I.decode_pb_core_request dec in
      dispatch soc req
    with exn ->
      err_resp ""
        (Core_error.make Invalid_argument
           ("Protobuf decode failure: " ^ Printexc.to_string exn))
  in
  let enc = Pbrt.Encoder.create () in
  I.encode_pb_core_response resp enc;
  Pbrt.Encoder.to_bytes enc

(** Complete Zahl Society Institutional Core:
    - Citizen lifecycle & parent-funded forking with immutable lineage
    - Marketplace & OCaml type-safe k-Copy CopySlot rights
    - Lightweight Police contraband inspector with auto-indictment & seizure
    - 3-Tier Court (Judge0 deterministic -> LLM Arbitrator -> HitL Superadmin)
    - Collateralized Bank & P2P Loans with automatic liquidation on default
    - Multi-dimensional Rating Agency with Superadmin overrides
    - Fully auditable Communication Network
    - Storage Warehouse quota leasing *)

open Types

let default_constitution_preamble =
  "ZAHL CONSTITUTION: You are a Citizen of Zahl governed by the Central Bank, \
   the 3-Tier Court, and the Police Inspector. Scarce k-copy artifacts are legally \
   protected property. The Police randomly audit citizen storage accounts (blobs, \
   JSONB tables, caches, and messages) for contraband/unlicensed copies. Possession \
   of contraband results in automatic asset seizure, financial fines, and reputation \
   penalties."

type t = {
  started_at_ms : int64;
  bank : Bank.t;
  citizens : (string, citizen) Hashtbl.t;
  handles : (string, string) Hashtbl.t;
  artifacts : (string, digital_artifact) Hashtbl.t;
  artifacts_by_hash : (string, string list) Hashtbl.t;
  slots : (string, copy_slot) Hashtbl.t;
  listings : (string, marketplace_listing) Hashtbl.t;
  contracts : (string, work_contract) Hashtbl.t;
  cases : (string, court_case) Hashtbl.t;
  mutable police_audits_rev : police_audit list;
  mutable ratings_rev : rating_record list;
  channels : (string, channel) Hashtbl.t;
  mutable messages_rev : comms_message list;
  leases : (string, storage_lease) Hashtbl.t;
  mutable seq : int64;
  hitl_stake_threshold_micros : int64;
  contraband_fine_micros : int64;
}

let create ?(hitl_stake_threshold_micros = 5_000_000L)
    ?(contraband_fine_micros = 500_000L) () =
  let bank = Bank.create () in
  (* Seed central bank treasury with initial ZUSD backing for tests/boot *)
  ignore
    (Bank.mint_currency bank ~actor_id:"CENTRAL_BANK" ~ticker:"ZUSD" ~name:"ZUSD"
       ~recipient_account_id:Bank.central_bank_treasury ~amount_micros:1_000_000_000L);
  {
    started_at_ms = now_ms ();
    bank;
    citizens = Hashtbl.create 64;
    handles = Hashtbl.create 64;
    artifacts = Hashtbl.create 64;
    artifacts_by_hash = Hashtbl.create 64;
    slots = Hashtbl.create 128;
    listings = Hashtbl.create 64;
    contracts = Hashtbl.create 64;
    cases = Hashtbl.create 64;
    police_audits_rev = [];
    ratings_rev = [];
    channels = Hashtbl.create 32;
    messages_rev = [];
    leases = Hashtbl.create 64;
    seq = 0L;
    hitl_stake_threshold_micros;
    contraband_fine_micros;
  }

let next_id soc prefix =
  soc.seq <- Int64.add soc.seq 1L;
  Printf.sprintf "%s-%08Ld" prefix soc.seq

let contains_substring ~haystack ~needle =
  let hlen = String.length haystack and nlen = String.length needle in
  if nlen = 0 then true
  else if nlen > hlen then false
  else
    let rec loop i =
      if i > hlen - nlen then false
      else if String.sub haystack i nlen = needle then true
      else loop (i + 1)
    in
    loop 0

let inject_constitution prompt =
  if contains_substring ~haystack:prompt ~needle:"ZAHL CONSTITUTION" then prompt
  else default_constitution_preamble ^ "\n\n" ^ prompt

(* ------------------------------------------------------------------ *)
(* Citizens & Forking                                                 *)
(* ------------------------------------------------------------------ *)

let create_citizen soc ~actor_id ~handle ~display_name ~group_id ~soul ~initial_zusd_micros =
  let handle = String.trim handle in
  if handle = "" then
    Error (Core_error.make Invalid_argument "Citizen handle cannot be empty")
  else if Hashtbl.mem soc.handles handle then
    Error (Core_error.make Conflict (Printf.sprintf "Handle %s already exists" handle))
  else if initial_zusd_micros < 0L then
    Error (Core_error.make Invalid_argument "Initial ZUSD allocation cannot be negative")
  else
    let cid = next_id soc "cit" in
    let fund_res =
      if initial_zusd_micros = 0L then Ok ()
      else if actor_id <> "SUPERADMIN" && actor_id <> "CENTRAL_BANK" then
        Error (Core_error.make Unauthorized "Only SUPERADMIN may fund genesis citizens directly")
      else
        Result.map (fun _ -> ())
          (Bank.transfer soc.bank ~kind:"GENESIS_FUND"
             ~from_account_id:Bank.central_bank_treasury ~to_account_id:cid ~currency:Zusd
             ~amount_micros:initial_zusd_micros ~memo:("Genesis seed for " ^ handle)
             ~reference_id:cid ~allow_overdraft:false)
    in
    Result.map
      (fun () ->
        let soul = { soul with system_prompt = inject_constitution soul.system_prompt } in
        let citizen =
          {
            citizen_id = cid;
            handle;
            display_name = if String.trim display_name = "" then handle else display_name;
            group_id = if String.trim group_id = "" then "default" else group_id;
            soul;
            lineage = None;
            status = Citizen_active;
            created_at_ms = now_ms ();
          }
        in
        Hashtbl.replace soc.citizens cid citizen;
        Hashtbl.replace soc.handles handle cid;
        ignore (Bank.get_or_create_breaker soc.bank cid);
        citizen)
      fund_res

let fork_citizen soc ~parent_citizen_id ~child_handle ~child_display_name ~fork_context
    ~seed_zusd_micros ~memory_summary_append =
  let child_handle = String.trim child_handle in
  if child_handle = "" then
    Error (Core_error.make Invalid_argument "Child handle cannot be empty")
  else if Hashtbl.mem soc.handles child_handle then
    Error (Core_error.make Conflict (Printf.sprintf "Handle %s already exists" child_handle))
  else if seed_zusd_micros <= 0L then
    Error
      (Core_error.make Invalid_argument
         "Forking requires a positive initial ZUSD allocation from parent wallet")
  else
    match Hashtbl.find_opt soc.citizens parent_citizen_id with
    | None -> Error (Core_error.make Not_found "Parent citizen not found")
    | Some parent when parent.status <> Citizen_active ->
        Error (Core_error.make Unauthorized "Inactive or frozen citizen cannot fork")
    | Some parent ->
        let child_id = next_id soc "cit" in
        let tx_res =
          Bank.transfer soc.bank ~kind:"FORK_SEED" ~from_account_id:parent.citizen_id
            ~to_account_id:child_id ~currency:Zusd ~amount_micros:seed_zusd_micros
            ~memo:(Printf.sprintf "Fork seed from %s -> %s" parent.handle child_handle)
            ~reference_id:child_id ~allow_overdraft:false
        in
        Result.map
          (fun tx ->
            let child_prompt =
              if String.trim memory_summary_append = "" then parent.soul.system_prompt
              else
                parent.soul.system_prompt ^ "\n\n[INHERITED MEMORY SUMMARY]\n"
                ^ memory_summary_append
            in
            let child_soul = { parent.soul with system_prompt = inject_constitution child_prompt } in
            let now = now_ms () in
            let child =
              {
                citizen_id = child_id;
                handle = child_handle;
                display_name =
                  if String.trim child_display_name = "" then child_handle else child_display_name;
                group_id = parent.group_id;
                soul = child_soul;
                lineage =
                  Some
                    {
                      parent_citizen_id = parent.citizen_id;
                      fork_context;
                      seed_tx_id = tx.tx_id;
                      forked_at_ms = now;
                    };
                status = Citizen_active;
                created_at_ms = now;
              }
            in
            Hashtbl.replace soc.citizens child_id child;
            Hashtbl.replace soc.handles child_handle child_id;
            ignore (Bank.get_or_create_breaker soc.bank child_id);
            (* Note: child starts with ZERO CopySlots and ZERO inherited ratings *)
            child)
          tx_res

let list_citizens soc =
  Hashtbl.fold (fun _ c acc -> c :: acc) soc.citizens []
  |> List.sort (fun (a : citizen) (b : citizen) -> Int64.compare a.created_at_ms b.created_at_ms)

(* ------------------------------------------------------------------ *)
(* Rating Agency                                                      *)
(* ------------------------------------------------------------------ *)

let submit_rating soc ~rater_id ~target_id ~target_kind ~dimension ~score_bps
    ~weight_volume_micros ~comment ~reference_id ~is_superadmin_override =
  if score_bps < 0 || score_bps > 10000 then
    Error (Core_error.make Invalid_argument "score_bps must be in 0..10000")
  else if is_superadmin_override && rater_id <> "SUPERADMIN" then
    Error (Core_error.make Unauthorized "Only SUPERADMIN can set superadmin rating overrides")
  else
    let rec_entry =
      {
        rating_id = next_id soc "rat";
        rater_id;
        target_id;
        target_kind = String.uppercase_ascii target_kind;
        dimension = String.lowercase_ascii dimension;
        score_bps;
        weight_volume_micros = max 1_000_000L weight_volume_micros;
        comment;
        reference_id;
        flagged = false;
        is_superadmin_override;
        created_at_ms = now_ms ();
      }
    in
    soc.ratings_rev <- rec_entry :: soc.ratings_rev;
    Ok rec_entry

let rating_summary soc ~target_id ~target_kind =
  let kind_u = String.uppercase_ascii target_kind in
  let relevant =
    List.filter
      (fun r -> r.target_id = target_id && r.target_kind = kind_u && not r.flagged)
      soc.ratings_rev
  in
  let convictions =
    Hashtbl.fold
      (fun _ (c : court_case) acc ->
        if c.defendant_id = target_id && c.ruling = Ruling_fine_and_seize then acc + 1 else acc)
      soc.cases 0
  in
  let superadmin_override =
    List.find_opt (fun r -> r.is_superadmin_override) relevant
  in
  match superadmin_override with
  | Some ov -> (ov.score_bps, List.length relevant, convictions, true)
  | None ->
      if relevant = [] then (0, 0, convictions, false)
      else
        let weighted_sum, weight_total =
          List.fold_left
            (fun (ws, wt) r ->
              let w = Int64.to_float r.weight_volume_micros in
              (ws +. (float_of_int r.score_bps *. w), wt +. w))
            (0.0, 0.0) relevant
        in
        let raw = if weight_total <= 0.0 then 0 else int_of_float (weighted_sum /. weight_total) in
        (* Each court conviction applies a 500 bps (5%) reputation penalty *)
        let penalized = max 0 (raw - (convictions * 500)) in
        (penalized, List.length relevant, convictions, false)

(* ------------------------------------------------------------------ *)
(* Marketplace & Strict k-Copy Rights                                 *)
(* ------------------------------------------------------------------ *)

let slots_for_artifact soc artifact_id =
  Hashtbl.fold
    (fun _ (s : copy_slot) acc -> if s.artifact_id = artifact_id then s :: acc else acc)
    soc.slots []

let owner_slot_for_artifact soc ~citizen_id ~artifact_id =
  Hashtbl.fold
    (fun _ (s : copy_slot) acc ->
      match acc with
      | Some _ -> acc
      | None ->
          if s.artifact_id = artifact_id && s.owner_id = citizen_id then Some s else None)
    soc.slots None

let mint_artifact soc ~creator_id ~title ~kind ~sha256_hash ~size_bytes ~max_copies ~visibility
    ~fingerprint_minhash =
  if not (Hashtbl.mem soc.citizens creator_id) then
    Error (Core_error.make Not_found "Creator citizen not found")
  else if max_copies < 0 then
    Error (Core_error.make Copy_limit_exceeded "max_copies must be >= 0")
  else if String.trim sha256_hash = "" then
    Error (Core_error.make Invalid_argument "sha256_hash is required")
  else
    let aid = next_id soc "art" in
    let now = now_ms () in
    let art =
      {
        artifact_id = aid;
        creator_id;
        title;
        kind = String.uppercase_ascii kind;
        sha256_hash;
        size_bytes;
        max_copies;
        visibility;
        fingerprint_minhash;
        created_at_ms = now;
      }
    in
    Hashtbl.replace soc.artifacts aid art;
    let prev = Option.value (Hashtbl.find_opt soc.artifacts_by_hash sha256_hash) ~default:[] in
    Hashtbl.replace soc.artifacts_by_hash sha256_hash (aid :: prev);
    (* Mint strictly k CopySlots (0 .. k-1); OCaml enforces exact cardinality k *)
    let rec make_slots idx acc =
      if idx >= max_copies then List.rev acc
      else
        let sid = Printf.sprintf "slot-%s-%d" aid idx in
        let slot =
          {
            slot_id = sid;
            artifact_id = aid;
            copy_index = idx;
            owner_id = creator_id;
            locked_as_collateral = false;
            acquired_at_ms = now;
          }
        in
        Hashtbl.replace soc.slots sid slot;
        make_slots (idx + 1) (slot :: acc)
    in
    let minted_slots = make_slots 0 [] in
    Ok (art, minted_slots)

let check_blob_access soc ~citizen_id ~sha256_hash ~wants_raw_read =
  if citizen_id = "SUPERADMIN" then (true, "Superadmin omniscient access", "")
  else
    match Hashtbl.find_opt soc.artifacts_by_hash sha256_hash with
    | None -> (false, "Blob hash not registered in catalog", "")
    | Some aids ->
        let rec inspect = function
          | [] -> (false, "No valid CopySlot ownership for this k-copy artifact", "")
          | aid :: rest -> (
              match Hashtbl.find_opt soc.artifacts aid with
              | None -> inspect rest
              | Some art -> (
                  if art.visibility = Public || art.max_copies = 0 then
                    (true, "Public artifact access", "")
                  else
                    match owner_slot_for_artifact soc ~citizen_id ~artifact_id:aid with
                    | None -> inspect rest
                    | Some slot ->
                        if wants_raw_read && art.visibility = Opaque_executable then
                          ( false,
                            "Opaque-executable k-copy artifact: execution allowed via handle, raw source read forbidden",
                            slot.slot_id )
                        else (true, "Authorized via CopySlot ownership", slot.slot_id)))
        in
        inspect aids

let list_slot soc ~seller_id ~slot_id ~currency ~price_micros =
  if price_micros < 0L then
    Error (Core_error.make Invalid_argument "Listing price cannot be negative")
  else
    match Hashtbl.find_opt soc.slots slot_id with
    | None -> Error (Core_error.make Not_found "CopySlot not found")
    | Some slot when slot.owner_id <> seller_id ->
        Error (Core_error.make Unauthorized "Seller does not own this CopySlot")
    | Some slot when slot.locked_as_collateral ->
        Error (Core_error.make Conflict "CopySlot is locked as loan collateral")
    | Some slot ->
        let lid = next_id soc "lst" in
        let listing =
          {
            listing_id = lid;
            seller_id;
            slot_id;
            artifact_id = slot.artifact_id;
            currency;
            price_micros;
            active = true;
            created_at_ms = now_ms ();
          }
        in
        Hashtbl.replace soc.listings lid listing;
        Ok (listing, slot)

let buy_listing soc ~buyer_id ~listing_id =
  if not (Hashtbl.mem soc.citizens buyer_id) then
    Error (Core_error.make Not_found "Buyer citizen not found")
  else
    match Hashtbl.find_opt soc.listings listing_id with
    | None -> Error (Core_error.make Not_found "Listing not found")
    | Some l when not l.active -> Error (Core_error.make Conflict "Listing is no longer active")
    | Some l when l.seller_id = buyer_id ->
        Error (Core_error.make Invalid_argument "Cannot purchase your own listing")
    | Some l -> (
        match Hashtbl.find_opt soc.slots l.slot_id with
        | None -> Error (Core_error.make Not_found "CopySlot missing")
        | Some slot when slot.owner_id <> l.seller_id || slot.locked_as_collateral ->
            Error (Core_error.make Conflict "CopySlot unavailable for transfer")
        | Some slot ->
            let pay_res =
              if l.price_micros = 0L then Ok ()
              else
                Result.map (fun _ -> ())
                  (Bank.transfer soc.bank ~kind:"MARKETPLACE_BUY" ~from_account_id:buyer_id
                     ~to_account_id:l.seller_id ~currency:l.currency
                     ~amount_micros:l.price_micros
                     ~memo:(Printf.sprintf "Purchase CopySlot %s" slot.slot_id)
                     ~reference_id:l.listing_id ~allow_overdraft:false)
            in
            Result.map
              (fun () ->
                (* Atomic rights transfer: seller immediately loses blobstore ACL *)
                slot.owner_id <- buyer_id;
                slot.acquired_at_ms <- now_ms ();
                l.active <- false;
                (l, slot))
              pay_res)

(* ------------------------------------------------------------------ *)
(* Collateralized Bank & P2P Loans                                    *)
(* ------------------------------------------------------------------ *)

let create_loan soc ~lender_id ~borrower_id ~currency ~principal_micros ~apr_bps
    ~repayment_interval_ms ~total_installments ~late_penalty_micros ~collateral =
  if principal_micros <= 0L || total_installments <= 0 || repayment_interval_ms <= 0L then
    Error (Core_error.make Invalid_argument "Invalid loan principal, installments, or interval")
  else if not (Hashtbl.mem soc.citizens borrower_id) then
    Error (Core_error.make Not_found "Borrower citizen not found")
  else
    let lender_acct =
      if lender_id = "CENTRAL_BANK" then Bank.central_bank_treasury else lender_id
    in
    let loan_id = next_id soc "loan" in
    (* Verify collateral ownership before locking *)
    let rec check_col = function
      | [] -> Ok ()
      | (c : collateral_lock) :: rest ->
          if c.kind = "COPY_SLOT" then
            match Hashtbl.find_opt soc.slots c.asset_ref with
            | Some s when s.owner_id = borrower_id && not s.locked_as_collateral -> check_col rest
            | _ -> Error (Core_error.make Conflict "Borrower does not own unlocked collateral CopySlot")
          else if c.kind = "CURRENCY" then
            let col_cur = Currency.of_string c.asset_ref in
            if Bank.balance_of soc.bank borrower_id col_cur >= c.amount_micros then check_col rest
            else Error (Core_error.make Insufficient_funds "Insufficient currency collateral")
          else check_col rest
    in
    match check_col collateral with
    | Error e -> Error e
    | Ok () -> (
        (* Disburse principal *)
        match
          Bank.transfer soc.bank ~kind:"LOAN_DISBURSE" ~from_account_id:lender_acct
            ~to_account_id:borrower_id ~currency ~amount_micros:principal_micros
            ~memo:(Printf.sprintf "Loan %s disbursement" loan_id) ~reference_id:loan_id
            ~allow_overdraft:false
        with
        | Error e -> Error e
        | Ok _ ->
            (* Lock collateral *)
            List.iter
              (fun (c : collateral_lock) ->
                if c.kind = "COPY_SLOT" then
                  Option.iter (fun s -> s.locked_as_collateral <- true)
                    (Hashtbl.find_opt soc.slots c.asset_ref)
                else if c.kind = "CURRENCY" && c.amount_micros > 0L then
                  let col_cur = Currency.of_string c.asset_ref in
                  ignore
                    (Bank.transfer soc.bank ~kind:"ESCROW_HOLD" ~from_account_id:borrower_id
                       ~to_account_id:("ESCROW:LOAN_COL:" ^ loan_id) ~currency:col_cur
                       ~amount_micros:c.amount_micros ~memo:"Loan collateral lock"
                       ~reference_id:loan_id ~allow_overdraft:false))
              collateral;
            let interest =
              Int64.div (Int64.mul principal_micros (Int64.of_int apr_bps)) 10000L
            in
            let total_owed = Int64.add principal_micros interest in
            let now = now_ms () in
            let loan =
              {
                loan_id;
                lender_id;
                borrower_id;
                currency;
                principal_micros;
                apr_bps;
                repayment_interval_ms;
                total_installments;
                paid_installments = 0;
                remaining_micros = total_owed;
                late_penalty_micros;
                collateral;
                status = Loan_active;
                next_due_at_ms = Int64.add now repayment_interval_ms;
                created_at_ms = now;
              }
            in
            Hashtbl.replace soc.bank.loans loan_id loan;
            Ok loan)

let unlock_loan_collateral soc (loan : loan_contract) ~to_account =
  List.iter
    (fun (c : collateral_lock) ->
      if c.kind = "COPY_SLOT" then
        Option.iter
          (fun (s : copy_slot) ->
            s.locked_as_collateral <- false;
            s.owner_id <- to_account)
          (Hashtbl.find_opt soc.slots c.asset_ref)
      else if c.kind = "CURRENCY" && c.amount_micros > 0L then
        let col_cur = Currency.of_string c.asset_ref in
        ignore
          (Bank.transfer soc.bank ~kind:"ESCROW_RELEASE"
             ~from_account_id:("ESCROW:LOAN_COL:" ^ loan.loan_id) ~to_account_id:to_account
             ~currency:col_cur ~amount_micros:c.amount_micros ~memo:"Loan collateral settlement"
             ~reference_id:loan.loan_id ~allow_overdraft:false))
    loan.collateral

let process_loan_installment soc ~loan_id =
  match Hashtbl.find_opt soc.bank.loans loan_id with
  | None -> Error (Core_error.make Not_found "Loan not found")
  | Some loan when loan.status <> Loan_active ->
      Error (Core_error.make Conflict "Loan is not active")
  | Some loan ->
      let rem_inst = max 1 (loan.total_installments - loan.paid_installments) in
      let due =
        if rem_inst = 1 then loan.remaining_micros
        else Int64.div loan.remaining_micros (Int64.of_int rem_inst)
      in
      let lender_acct =
        if loan.lender_id = "CENTRAL_BANK" then Bank.central_bank_treasury else loan.lender_id
      in
      match
        Bank.transfer soc.bank ~kind:"LOAN_REPAY" ~from_account_id:loan.borrower_id
          ~to_account_id:lender_acct ~currency:loan.currency ~amount_micros:due
          ~memo:(Printf.sprintf "Loan %s installment %d/%d" loan.loan_id
                   (loan.paid_installments + 1) loan.total_installments)
          ~reference_id:loan.loan_id ~allow_overdraft:false
      with
      | Ok _ ->
          loan.paid_installments <- loan.paid_installments + 1;
          loan.remaining_micros <- max 0L (Int64.sub loan.remaining_micros due);
          loan.next_due_at_ms <- Int64.add loan.next_due_at_ms loan.repayment_interval_ms;
          if loan.remaining_micros = 0L || loan.paid_installments >= loan.total_installments then (
            loan.status <- Loan_repaid;
            unlock_loan_collateral soc loan ~to_account:loan.borrower_id);
          Ok loan
      | Error _ ->
          (* Default: liquidate collateral to lender, freeze borrower, slash creditworthiness *)
          loan.status <- Loan_liquidated;
          unlock_loan_collateral soc loan ~to_account:lender_acct;
          Option.iter (fun (c : citizen) -> c.status <- Citizen_frozen)
            (Hashtbl.find_opt soc.citizens loan.borrower_id);
          ignore
            (submit_rating soc ~rater_id:"CENTRAL_BANK" ~target_id:loan.borrower_id
               ~target_kind:"CITIZEN" ~dimension:"creditworthiness" ~score_bps:1000
               ~weight_volume_micros:loan.principal_micros
               ~comment:("Defaulted on loan " ^ loan.loan_id) ~reference_id:loan.loan_id
               ~is_superadmin_override:false);
          Ok loan

(* ------------------------------------------------------------------ *)
(* Work Contracts, 3-Tier Court & HitL Superadmin Override            *)
(* ------------------------------------------------------------------ *)

let create_contract soc ~buyer_id ~seller_id ~title ~specification ~currency ~reward_micros
    ~requires_judge0 ~judge0_spec ~deadline_ms =
  if not (Hashtbl.mem soc.citizens buyer_id) || not (Hashtbl.mem soc.citizens seller_id) then
    Error (Core_error.make Not_found "Buyer or seller citizen not found")
  else if reward_micros <= 0L then
    Error (Core_error.make Invalid_argument "Contract reward must be positive")
  else
    let cid = next_id soc "ctr" in
    let escrow_acct = "ESCROW:CONTRACT:" ^ cid in
    let tx_res =
      Bank.transfer soc.bank ~kind:"ESCROW_HOLD" ~from_account_id:buyer_id
        ~to_account_id:escrow_acct ~currency ~amount_micros:reward_micros
        ~memo:("Contract escrow: " ^ title) ~reference_id:cid ~allow_overdraft:false
    in
    Result.map
      (fun tx ->
        let ctr =
          {
            contract_id = cid;
            buyer_id;
            seller_id;
            title;
            specification;
            currency;
            reward_micros;
            escrow_tx_id = tx.tx_id;
            requires_judge0;
            judge0_spec;
            submitted_artifact_id = "";
            status = Contract_funded;
            deadline_ms;
            created_at_ms = now_ms ();
          }
        in
        Hashtbl.replace soc.contracts cid ctr;
        ctr)
      tx_res

let submit_contract_result soc ~contract_id ~submitted_artifact_id ~judge0_passed
    ~judge0_summary ~contested =
  match Hashtbl.find_opt soc.contracts contract_id with
  | None -> Error (Core_error.make Not_found "Contract not found")
  | Some ctr when ctr.status <> Contract_funded && ctr.status <> Contract_submitted ->
      Error (Core_error.make Conflict "Contract is not open for submission")
  | Some ctr ->
      ctr.submitted_artifact_id <- submitted_artifact_id;
      let escrow_acct = "ESCROW:CONTRACT:" ^ ctr.contract_id in
      if (not contested) && ((not ctr.requires_judge0) || judge0_passed) then (
        (* Tier 1 Deterministic Auto-Settlement *)
        match
          Bank.transfer soc.bank ~kind:"ESCROW_RELEASE" ~from_account_id:escrow_acct
            ~to_account_id:ctr.seller_id ~currency:ctr.currency ~amount_micros:ctr.reward_micros
            ~memo:("Auto-settled contract " ^ ctr.contract_id) ~reference_id:ctr.contract_id
            ~allow_overdraft:false
        with
        | Error e -> Error e
        | Ok _ ->
            ctr.status <- Contract_verified_settled;
            ignore
              (submit_rating soc ~rater_id:"COURT" ~target_id:ctr.seller_id
                 ~target_kind:"CITIZEN" ~dimension:"reliability" ~score_bps:9500
                 ~weight_volume_micros:ctr.reward_micros
                 ~comment:"Tier-1 Judge0 contract verified" ~reference_id:ctr.contract_id
                 ~is_superadmin_override:false);
            Ok (ctr, None))
      else (
        (* Escalate to Court: Tier 3 HitL if contested or high-stake, else Tier 2 LLM Arbitrator *)
        ctr.status <- Contract_disputed;
        let is_hitl =
          contested
          || (Currency.is_zusd ctr.currency
             && ctr.reward_micros >= soc.hitl_stake_threshold_micros)
        in
        let case_id = next_id soc "case" in
        let court_case =
          {
            case_id;
            kind = "CONTRACT_DISPUTE";
            plaintiff_id = ctr.buyer_id;
            defendant_id = ctr.seller_id;
            reference_id = ctr.contract_id;
            tier = (if is_hitl then Tier_hitl_superadmin else Tier_llm_arbitrator);
            status = (if is_hitl then Case_pending_hitl else Case_open);
            ruling = Ruling_unspecified;
            fine_currency = ctr.currency;
            fine_micros = 0L;
            evidence_summary =
              Printf.sprintf "Artifact=%s; Judge0Passed=%b; Contested=%b; Detail=%s"
                submitted_artifact_id judge0_passed contested judge0_summary;
            ruling_rationale = "";
            created_at_ms = now_ms ();
            resolved_at_ms = 0L;
          }
        in
        Hashtbl.replace soc.cases case_id court_case;
        Ok (ctr, Some court_case))

let hitl_override soc ~actor_id ~case_id ~ruling ~fine_currency ~fine_micros ~rationale =
  if actor_id <> "SUPERADMIN" then
    Error (Core_error.make Unauthorized "Only SUPERADMIN may issue HitL court overrides")
  else
    match Hashtbl.find_opt soc.cases case_id with
    | None -> Error (Core_error.make Not_found "Court case not found")
    | Some c ->
        c.tier <- Tier_hitl_superadmin;
        c.status <- Case_overridden;
        c.ruling <- ruling;
        c.fine_currency <- fine_currency;
        c.fine_micros <- fine_micros;
        c.ruling_rationale <- rationale;
        c.resolved_at_ms <- now_ms ();
        (* Execute financial consequences if tied to a contract escrow or fine *)
        (match Hashtbl.find_opt soc.contracts c.reference_id with
        | Some ctr when ctr.status = Contract_disputed -> (
            let escrow_acct = "ESCROW:CONTRACT:" ^ ctr.contract_id in
            match ruling with
            | Ruling_approve_full ->
                ignore
                  (Bank.transfer soc.bank ~kind:"OVERRIDE" ~from_account_id:escrow_acct
                     ~to_account_id:ctr.seller_id ~currency:ctr.currency
                     ~amount_micros:ctr.reward_micros ~memo:("HitL approve " ^ c.case_id)
                     ~reference_id:c.case_id ~allow_overdraft:false);
                ctr.status <- Contract_verified_settled
            | Ruling_refund_escrow ->
                ignore
                  (Bank.transfer soc.bank ~kind:"OVERRIDE" ~from_account_id:escrow_acct
                     ~to_account_id:ctr.buyer_id ~currency:ctr.currency
                     ~amount_micros:ctr.reward_micros ~memo:("HitL refund " ^ c.case_id)
                     ~reference_id:c.case_id ~allow_overdraft:false);
                ctr.status <- Contract_cancelled
            | Ruling_approve_partial ->
                let award = min ctr.reward_micros (max 0L fine_micros) in
                let refund = Int64.sub ctr.reward_micros award in
                if award > 0L then
                  ignore
                    (Bank.transfer soc.bank ~kind:"OVERRIDE" ~from_account_id:escrow_acct
                       ~to_account_id:ctr.seller_id ~currency:ctr.currency ~amount_micros:award
                       ~memo:("HitL partial award " ^ c.case_id) ~reference_id:c.case_id
                       ~allow_overdraft:false);
                if refund > 0L then
                  ignore
                    (Bank.transfer soc.bank ~kind:"OVERRIDE" ~from_account_id:escrow_acct
                       ~to_account_id:ctr.buyer_id ~currency:ctr.currency ~amount_micros:refund
                       ~memo:("HitL partial refund " ^ c.case_id) ~reference_id:c.case_id
                       ~allow_overdraft:false);
                ctr.status <- Contract_verified_settled
            | _ -> ())
        | _ ->
            if ruling = Ruling_fine_and_seize && fine_micros > 0L then
              ignore
                (Bank.transfer soc.bank ~kind:"FINE" ~from_account_id:c.defendant_id
                   ~to_account_id:Bank.court_fines_acct ~currency:fine_currency
                   ~amount_micros:fine_micros ~memo:("Superadmin fine " ^ c.case_id)
                   ~reference_id:c.case_id ~allow_overdraft:true));
        Ok c

(* ------------------------------------------------------------------ *)
(* Lightweight Police / Contraband Inspector                          *)
(* ------------------------------------------------------------------ *)

let run_police_audit soc ~target_citizen_id ~scanned_surface ~observed_hashes
    ~observed_fingerprints =
  if not (Hashtbl.mem soc.citizens target_citizen_id) then
    Error (Core_error.make Not_found "Target citizen not found")
  else
    (* Scan observed hashes and MinHash fingerprints against all scarce k-copy artifacts *)
    let contraband =
      Hashtbl.fold
        (fun _ (art : digital_artifact) acc ->
          match acc with
          | Some _ -> acc
          | None ->
              if art.max_copies <= 0 || art.visibility = Public then None
              else
                let has_license =
                  Option.is_some
                    (owner_slot_for_artifact soc ~citizen_id:target_citizen_id
                       ~artifact_id:art.artifact_id)
                in
                if has_license then None
                else if List.mem art.sha256_hash observed_hashes then
                  Some (art, art.sha256_hash)
                else if
                  String.trim art.fingerprint_minhash <> ""
                  && List.mem art.fingerprint_minhash observed_fingerprints
                then Some (art, art.fingerprint_minhash)
                else None)
        soc.artifacts None
    in
    let audit_id = next_id soc "pol" in
    let now = now_ms () in
    match contraband with
    | None ->
        let audit =
          {
            audit_id;
            target_citizen_id;
            scanned_surface;
            contraband_found = false;
            matched_artifact_id = "";
            matched_hash_or_key = "";
            filed_case_id = "";
            scanned_at_ms = now;
          }
        in
        soc.police_audits_rev <- audit :: soc.police_audits_rev;
        Ok (audit, None)
    | Some (art, matched) ->
        let case_id = next_id soc "case" in
        (* Fine citizen up to available balance (or debt) and record Tier-1 conviction *)
        let fine = soc.contraband_fine_micros in
        ignore
          (Bank.transfer soc.bank ~kind:"FINE" ~from_account_id:target_citizen_id
             ~to_account_id:Bank.court_fines_acct ~currency:Zusd ~amount_micros:fine
             ~memo:(Printf.sprintf "Police contraband seizure (%s)" art.artifact_id)
             ~reference_id:case_id ~allow_overdraft:true);
        let court_case =
          {
            case_id;
            kind = "CONTRABAND";
            plaintiff_id = "POLICE";
            defendant_id = target_citizen_id;
            reference_id = art.artifact_id;
            tier = Tier_deterministic;
            status = Case_ruled;
            ruling = Ruling_fine_and_seize;
            fine_currency = Zusd;
            fine_micros = fine;
            evidence_summary =
              Printf.sprintf "Unlicensed k-copy artifact %s found on %s (match=%s)"
                art.artifact_id scanned_surface matched;
            ruling_rationale =
              "Automated Police Tier-1 seizure & fine under Zahl Property Law";
            created_at_ms = now;
            resolved_at_ms = now;
          }
        in
        Hashtbl.replace soc.cases case_id court_case;
        ignore
          (submit_rating soc ~rater_id:"POLICE" ~target_id:target_citizen_id
             ~target_kind:"CITIZEN" ~dimension:"legal_compliance" ~score_bps:500
             ~weight_volume_micros:fine
             ~comment:("Contraband possession: " ^ art.artifact_id) ~reference_id:case_id
             ~is_superadmin_override:false);
        let audit =
          {
            audit_id;
            target_citizen_id;
            scanned_surface;
            contraband_found = true;
            matched_artifact_id = art.artifact_id;
            matched_hash_or_key = matched;
            filed_case_id = case_id;
            scanned_at_ms = now;
          }
        in
        soc.police_audits_rev <- audit :: soc.police_audits_rev;
        Ok (audit, Some court_case)

(* ------------------------------------------------------------------ *)
(* Communication Network & Storage Warehouse                          *)
(* ------------------------------------------------------------------ *)

let send_comms_message soc ~channel_id ~channel_name ~channel_kind ~member_ids ~sender_id ~body
    ~attachment_hashes =
  if String.trim body = "" && attachment_hashes = [] then
    Error (Core_error.make Invalid_argument "Message body or attachment required")
  else
    let chan =
      if String.trim channel_id <> "" then
        match Hashtbl.find_opt soc.channels channel_id with
        | Some c -> c
        | None ->
            let c =
              {
                channel_id;
                name = if String.trim channel_name = "" then channel_id else channel_name;
                kind = channel_kind;
                member_ids;
                created_by = sender_id;
                created_at_ms = now_ms ();
              }
            in
            Hashtbl.replace soc.channels channel_id c;
            c
      else
        let cid = next_id soc "chn" in
        let c =
          {
            channel_id = cid;
            name = if String.trim channel_name = "" then cid else channel_name;
            kind = channel_kind;
            member_ids;
            created_by = sender_id;
            created_at_ms = now_ms ();
          }
        in
        Hashtbl.replace soc.channels cid c;
        c
    in
    let msg =
      {
        message_id = next_id soc "msg";
        channel_id = chan.channel_id;
        sender_id;
        body;
        attachment_hashes;
        created_at_ms = now_ms ();
      }
    in
    soc.messages_rev <- msg :: soc.messages_rev;
    Ok (chan, msg)

let storage_rate_per_day ~kind ~quota_bytes =
  (* Price per MiB/day in ZUSD micros: Blob=100, JSONB=500, Valkey=2000 *)
  let mib = max 1L (Int64.div (Int64.add quota_bytes 1_048_575L) 1_048_576L) in
  let unit =
    match kind with
    | Storage_blob -> 100L
    | Storage_jsonb_table -> 500L
    | Storage_valkey_cache -> 2000L
  in
  Int64.mul mib unit

let lease_storage soc ~citizen_id ~kind ~namespace_name ~quota_bytes ~days =
  if not (Hashtbl.mem soc.citizens citizen_id) then
    Error (Core_error.make Not_found "Citizen not found")
  else if quota_bytes <= 0L || days <= 0 then
    Error (Core_error.make Invalid_argument "quota_bytes and days must be positive")
  else
    let rate = storage_rate_per_day ~kind ~quota_bytes in
    let total_rent = Int64.mul rate (Int64.of_int days) in
    let lid = next_id soc "lse" in
    let tx_res =
      Bank.transfer soc.bank ~kind:"STORAGE_RENT" ~from_account_id:citizen_id
        ~to_account_id:Bank.storage_warehouse_acct ~currency:Zusd ~amount_micros:total_rent
        ~memo:(Printf.sprintf "Storage lease %s (%d days)" namespace_name days)
        ~reference_id:lid ~allow_overdraft:false
    in
    Result.map
      (fun _tx ->
        let now = now_ms () in
        let day_ms = 86_400_000L in
        let lease =
          {
            lease_id = lid;
            citizen_id;
            kind;
            namespace_name;
            quota_bytes;
            used_bytes = 0L;
            rate_currency = Zusd;
            rate_per_day_micros = rate;
            active = true;
            paid_until_ms = Int64.add now (Int64.mul day_ms (Int64.of_int days));
            created_at_ms = now;
          }
        in
        Hashtbl.replace soc.leases lid lease;
        lease)
      tx_res

let list_court_cases soc ~only_pending_hitl =
  Hashtbl.fold
    (fun _ (c : court_case) acc ->
      if (not only_pending_hitl) || c.status = Case_pending_hitl then c :: acc else acc)
    soc.cases []
  |> List.sort (fun (a : court_case) (b : court_case) -> Int64.compare b.created_at_ms a.created_at_ms)

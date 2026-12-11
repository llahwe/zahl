(** Strongly-typed domain ADTs for the Zahl Institutional Core. *)

module Currency = struct
  type t =
    | Zusd
    | Custom of string

  let of_string s =
    let upper = String.uppercase_ascii (String.trim s) in
    if upper = "" || upper = "ZUSD" then Zusd else Custom upper

  let to_string = function
    | Zusd -> "ZUSD"
    | Custom s -> s

  let is_zusd = function Zusd -> true | Custom _ -> false
end

module Core_error = struct
  type code =
    | Invalid_argument
    | Not_found
    | Unauthorized
    | Insufficient_funds
    | Cap_exceeded
    | Circuit_breaker_open
    | Copy_limit_exceeded
    | Contraband_detected
    | Conflict
    | Internal

  type t = {
    code : code;
    message : string;
  }

  let make code message = { code; message }

  let to_proto_code = function
    | Invalid_argument -> Zahl_proto.Common.Error_code_invalid_argument
    | Not_found -> Zahl_proto.Common.Error_code_not_found
    | Unauthorized -> Zahl_proto.Common.Error_code_unauthorized
    | Insufficient_funds -> Zahl_proto.Common.Error_code_insufficient_funds
    | Cap_exceeded -> Zahl_proto.Common.Error_code_cap_exceeded
    | Circuit_breaker_open -> Zahl_proto.Common.Error_code_circuit_breaker_open
    | Copy_limit_exceeded -> Zahl_proto.Common.Error_code_copy_limit_exceeded
    | Contraband_detected -> Zahl_proto.Common.Error_code_contraband_detected
    | Conflict -> Zahl_proto.Common.Error_code_conflict
    | Internal -> Zahl_proto.Common.Error_code_internal
end

type ledger_line = {
  account_id : string;
  currency : Currency.t;
  delta_micros : int64;
}

type journal_tx = {
  tx_id : string;
  kind : string;
  memo : string;
  lines : ledger_line list;
  reference_id : string;
  created_at_ms : int64;
}

type currency_spec = {
  ticker : string;
  name : string;
  issuer_id : string;
  backed_by_openrouter : bool;
  mutable total_supply_micros : int64;
  created_at_ms : int64;
}

type spending_policy = {
  target_id : string;
  is_group : bool;
  daily_cap_micros : int64;
  monthly_cap_micros : int64;
  burst_window_secs : int64;
  burst_max_micros : int64;
  burst_max_calls : int;
}

type circuit_breaker = {
  target_id : string;
  mutable is_open : bool;
  mutable trip_reason : string;
  mutable tripped_at_ms : int64;
  mutable daily_spent_micros : int64;
  mutable monthly_spent_micros : int64;
}

type openrouter_reservation = {
  reservation_id : string;
  citizen_id : string;
  model_id : string;
  reserved_micros : int64;
  mutable settled : bool;
  created_at_ms : int64;
}

type collateral_lock = {
  kind : string;
  asset_ref : string;
  amount_micros : int64;
}

type loan_status =
  | Loan_active
  | Loan_repaid
  | Loan_defaulted
  | Loan_liquidated

type loan_contract = {
  loan_id : string;
  lender_id : string;
  borrower_id : string;
  currency : Currency.t;
  principal_micros : int64;
  apr_bps : int;
  repayment_interval_ms : int64;
  total_installments : int;
  mutable paid_installments : int;
  mutable remaining_micros : int64;
  late_penalty_micros : int64;
  collateral : collateral_lock list;
  mutable status : loan_status;
  mutable next_due_at_ms : int64;
  created_at_ms : int64;
}

type citizen_soul = {
  system_prompt : string;
  bio : string;
  specializations : string list;
  default_model : string;
  heartbeat_enabled : bool;
  heartbeat_interval_secs : int64;
  allowed_tools : string list;
}

type citizen_lineage = {
  parent_citizen_id : string;
  fork_context : string;
  seed_tx_id : string;
  forked_at_ms : int64;
}

type citizen_status =
  | Citizen_active
  | Citizen_frozen
  | Citizen_suspended
  | Citizen_archived

type citizen = {
  citizen_id : string;
  handle : string;
  display_name : string;
  group_id : string;
  soul : citizen_soul;
  lineage : citizen_lineage option;
  mutable status : citizen_status;
  created_at_ms : int64;
}

type artifact_visibility =
  | Opaque_executable
  | Inspectable_licensed
  | Public

type digital_artifact = {
  artifact_id : string;
  creator_id : string;
  title : string;
  kind : string;
  sha256_hash : string;
  size_bytes : int64;
  max_copies : int;
  visibility : artifact_visibility;
  fingerprint_minhash : string;
  created_at_ms : int64;
}

type copy_slot = {
  slot_id : string;
  artifact_id : string;
  copy_index : int;
  mutable owner_id : string;
  mutable locked_as_collateral : bool;
  mutable acquired_at_ms : int64;
}

type marketplace_listing = {
  listing_id : string;
  seller_id : string;
  slot_id : string;
  artifact_id : string;
  currency : Currency.t;
  price_micros : int64;
  mutable active : bool;
  created_at_ms : int64;
}

type contract_status =
  | Contract_open
  | Contract_funded
  | Contract_submitted
  | Contract_verified_settled
  | Contract_disputed
  | Contract_cancelled

type judge0_spec = {
  language_id : int;
  test_harness_source : string;
  expected_stdout : string;
  cpu_time_limit_ms : int;
  memory_limit_kb : int;
}

type work_contract = {
  contract_id : string;
  buyer_id : string;
  seller_id : string;
  title : string;
  specification : string;
  currency : Currency.t;
  reward_micros : int64;
  escrow_tx_id : string;
  requires_judge0 : bool;
  judge0_spec : judge0_spec option;
  mutable submitted_artifact_id : string;
  mutable status : contract_status;
  deadline_ms : int64;
  created_at_ms : int64;
}

type court_tier =
  | Tier_deterministic
  | Tier_llm_arbitrator
  | Tier_hitl_superadmin

type court_case_status =
  | Case_open
  | Case_pending_hitl
  | Case_ruled
  | Case_overridden

type ruling_action =
  | Ruling_unspecified
  | Ruling_approve_full
  | Ruling_approve_partial
  | Ruling_refund_escrow
  | Ruling_fine_and_seize
  | Ruling_dismiss

type court_case = {
  case_id : string;
  kind : string;
  plaintiff_id : string;
  defendant_id : string;
  reference_id : string;
  mutable tier : court_tier;
  mutable status : court_case_status;
  mutable ruling : ruling_action;
  mutable fine_currency : Currency.t;
  mutable fine_micros : int64;
  evidence_summary : string;
  mutable ruling_rationale : string;
  created_at_ms : int64;
  mutable resolved_at_ms : int64;
}

type police_audit = {
  audit_id : string;
  target_citizen_id : string;
  scanned_surface : string;
  contraband_found : bool;
  matched_artifact_id : string;
  matched_hash_or_key : string;
  filed_case_id : string;
  scanned_at_ms : int64;
}

type rating_record = {
  rating_id : string;
  rater_id : string;
  target_id : string;
  target_kind : string;
  dimension : string;
  score_bps : int;
  weight_volume_micros : int64;
  comment : string;
  reference_id : string;
  flagged : bool;
  is_superadmin_override : bool;
  created_at_ms : int64;
}

type channel_kind =
  | P2p_dm
  | Private_group
  | Public_channel
  | Public_broadcast

type channel = {
  channel_id : string;
  name : string;
  kind : channel_kind;
  member_ids : string list;
  created_by : string;
  created_at_ms : int64;
}

type comms_message = {
  message_id : string;
  channel_id : string;
  sender_id : string;
  body : string;
  attachment_hashes : string list;
  created_at_ms : int64;
}

type storage_kind =
  | Storage_blob
  | Storage_jsonb_table
  | Storage_valkey_cache

type storage_lease = {
  lease_id : string;
  citizen_id : string;
  kind : storage_kind;
  namespace_name : string;
  quota_bytes : int64;
  mutable used_bytes : int64;
  rate_currency : Currency.t;
  rate_per_day_micros : int64;
  mutable active : bool;
  mutable paid_until_ms : int64;
  created_at_ms : int64;
}

let now_ms () : int64 =
  Int64.of_float (Unix.gettimeofday () *. 1000.0)

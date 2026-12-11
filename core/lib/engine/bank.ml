(** Central Bank: append-only double-entry ledger, OpenRouter defense-in-depth
    spending policies & circuit breakers, custom currencies, and collateralized loans. *)

open Types

type t = {
  currencies : (string, currency_spec) Hashtbl.t;
  balances : (string * string, int64) Hashtbl.t;
  mutable ledger_rev : journal_tx list;
  mutable tx_seq : int64;
  policies : (string, spending_policy) Hashtbl.t;
  breakers : (string, circuit_breaker) Hashtbl.t;
  reservations : (string, openrouter_reservation) Hashtbl.t;
  loans : (string, loan_contract) Hashtbl.t;
}

let central_bank_treasury = "CENTRAL_BANK:TREASURY"
let openrouter_sink = "CENTRAL_BANK:OPENROUTER_SPEND"
let storage_warehouse_acct = "SYSTEM:STORAGE_WAREHOUSE"
let court_fines_acct = "SYSTEM:COURT_FINES"

let create () =
  let currencies = Hashtbl.create 16 in
  Hashtbl.replace currencies "ZUSD"
    {
      ticker = "ZUSD";
      name = "Zahl OpenRouter Reserve Micro-Dollar";
      issuer_id = "CENTRAL_BANK";
      backed_by_openrouter = true;
      total_supply_micros = 0L;
      created_at_ms = now_ms ();
    };
  {
    currencies;
    balances = Hashtbl.create 128;
    ledger_rev = [];
    tx_seq = 0L;
    policies = Hashtbl.create 64;
    breakers = Hashtbl.create 64;
    reservations = Hashtbl.create 64;
    loans = Hashtbl.create 64;
  }

let next_id bank prefix =
  bank.tx_seq <- Int64.add bank.tx_seq 1L;
  Printf.sprintf "%s-%08Ld" prefix bank.tx_seq

let balance_of bank account_id currency =
  let key = (account_id, Currency.to_string currency) in
  match Hashtbl.find_opt bank.balances key with
  | Some v -> v
  | None -> 0L

let get_or_create_breaker bank target_id =
  match Hashtbl.find_opt bank.breakers target_id with
  | Some b -> b
  | None ->
      let b =
        {
          target_id;
          is_open = false;
          trip_reason = "";
          tripped_at_ms = 0L;
          daily_spent_micros = 0L;
          monthly_spent_micros = 0L;
        }
      in
      Hashtbl.replace bank.breakers target_id b;
      b

(** Verify double-entry sum(delta_micros) = 0 per currency and append immutably. *)
let post_journal bank ~kind ~memo ~reference_id ~lines =
  if lines = [] then
    Error (Core_error.make Invalid_argument "Journal transaction requires at least two lines")
  else
    let sums = Hashtbl.create 4 in
    List.iter
      (fun (l : ledger_line) ->
        let c = Currency.to_string l.currency in
        let prev = Option.value (Hashtbl.find_opt sums c) ~default:0L in
        Hashtbl.replace sums c (Int64.add prev l.delta_micros))
      lines;
    let unbalanced =
      Hashtbl.fold
        (fun c total acc -> if total <> 0L then (c, total) :: acc else acc)
        sums []
    in
    match unbalanced with
    | (c, diff) :: _ ->
        Error
          (Core_error.make Internal
             (Printf.sprintf "Unbalanced double-entry tx for %s (delta=%Ld)" c diff))
    | [] ->
        let tx =
          {
            tx_id = next_id bank "tx";
            kind;
            memo;
            lines;
            reference_id;
            created_at_ms = now_ms ();
          }
        in
        List.iter
          (fun (l : ledger_line) ->
            let key = (l.account_id, Currency.to_string l.currency) in
            let prev = Option.value (Hashtbl.find_opt bank.balances key) ~default:0L in
            Hashtbl.replace bank.balances key (Int64.add prev l.delta_micros))
          lines;
        bank.ledger_rev <- tx :: bank.ledger_rev;
        Ok tx

let mint_currency bank ~actor_id ~ticker ~name ~recipient_account_id ~amount_micros =
  if amount_micros <= 0L then
    Error (Core_error.make Invalid_argument "Mint amount must be positive")
  else
    let cur = Currency.of_string ticker in
    let ticker_str = Currency.to_string cur in
    let is_superadmin = actor_id = "SUPERADMIN" || actor_id = "CENTRAL_BANK" in
    if Currency.is_zusd cur && not is_superadmin then
      Error
        (Core_error.make Unauthorized
           "Only SUPERADMIN / CENTRAL_BANK may mint OpenRouter-backed ZUSD")
    else
      let spec =
        match Hashtbl.find_opt bank.currencies ticker_str with
        | Some existing ->
            if existing.issuer_id <> actor_id && not is_superadmin then None
            else Some existing
        | None ->
            let fresh =
              {
                ticker = ticker_str;
                name = if String.trim name = "" then ticker_str else name;
                issuer_id = actor_id;
                backed_by_openrouter = false;
                total_supply_micros = 0L;
                created_at_ms = now_ms ();
              }
            in
            Hashtbl.replace bank.currencies ticker_str fresh;
            Some fresh
      in
      match spec with
      | None ->
          Error
            (Core_error.make Unauthorized
               (Printf.sprintf "Actor %s is not issuer of currency %s" actor_id ticker_str))
      | Some sp ->
          let issuer_contra = Printf.sprintf "ISSUER_CONTRA:%s" ticker_str in
          let res =
            post_journal bank ~kind:"MINT"
              ~memo:(Printf.sprintf "Mint %Ld %s to %s" amount_micros ticker_str recipient_account_id)
              ~reference_id:recipient_account_id
              ~lines:
                [
                  { account_id = issuer_contra; currency = cur; delta_micros = Int64.neg amount_micros };
                  { account_id = recipient_account_id; currency = cur; delta_micros = amount_micros };
                ]
          in
          Result.map
            (fun tx ->
              sp.total_supply_micros <- Int64.add sp.total_supply_micros amount_micros;
              tx)
            res

let transfer bank ~kind ~from_account_id ~to_account_id ~currency ~amount_micros ~memo ~reference_id
    ~allow_overdraft =
  if amount_micros <= 0L then
    Error (Core_error.make Invalid_argument "Transfer amount must be positive")
  else if from_account_id = to_account_id then
    Error (Core_error.make Invalid_argument "Cannot transfer to same account")
  else
    let cur_str = Currency.to_string currency in
    if not (Hashtbl.mem bank.currencies cur_str) then
      Error (Core_error.make Not_found (Printf.sprintf "Unknown currency %s" cur_str))
    else
      let bal = balance_of bank from_account_id currency in
      if (not allow_overdraft) && bal < amount_micros then
        Error
          (Core_error.make Insufficient_funds
             (Printf.sprintf "Account %s has %Ld %s, needs %Ld" from_account_id bal cur_str
                amount_micros))
      else
        post_journal bank ~kind ~memo ~reference_id
          ~lines:
            [
              { account_id = from_account_id; currency; delta_micros = Int64.neg amount_micros };
              { account_id = to_account_id; currency; delta_micros = amount_micros };
            ]

let set_spending_policy bank (policy : spending_policy) =
  if policy.daily_cap_micros < 0L || policy.monthly_cap_micros < 0L then
    Error (Core_error.make Invalid_argument "Spending caps must be non-negative")
  else (
    Hashtbl.replace bank.policies policy.target_id policy;
    ignore (get_or_create_breaker bank policy.target_id);
    Ok policy)

let trip_breaker bank target_id reason =
  let b = get_or_create_breaker bank target_id in
  b.is_open <- true;
  b.trip_reason <- reason;
  b.tripped_at_ms <- now_ms ();
  b

let reset_circuit_breaker bank ~actor_id ~target_id =
  if actor_id <> "SUPERADMIN" then
    Error (Core_error.make Unauthorized "Only SUPERADMIN can reset a tripped circuit breaker")
  else
    let b = get_or_create_breaker bank target_id in
    b.is_open <- false;
    b.trip_reason <- "";
    b.tripped_at_ms <- 0L;
    Ok b

let check_policy_and_trip bank target_id requested_micros =
  let breaker = get_or_create_breaker bank target_id in
  if breaker.is_open then
    Error
      (Core_error.make Circuit_breaker_open
         (Printf.sprintf "Circuit breaker OPEN for %s: %s" target_id breaker.trip_reason))
  else
    match Hashtbl.find_opt bank.policies target_id with
    | None -> Ok breaker
    | Some p ->
        let next_daily = Int64.add breaker.daily_spent_micros requested_micros in
        let next_monthly = Int64.add breaker.monthly_spent_micros requested_micros in
        if p.daily_cap_micros > 0L && next_daily > p.daily_cap_micros then (
          let reason =
            Printf.sprintf "Daily cap exceeded (%Ld > %Ld ZUSD micros)" next_daily
              p.daily_cap_micros
          in
          ignore (trip_breaker bank target_id reason);
          Error (Core_error.make Cap_exceeded reason))
        else if p.monthly_cap_micros > 0L && next_monthly > p.monthly_cap_micros then (
          let reason =
            Printf.sprintf "Monthly cap exceeded (%Ld > %Ld ZUSD micros)" next_monthly
              p.monthly_cap_micros
          in
          ignore (trip_breaker bank target_id reason);
          Error (Core_error.make Cap_exceeded reason))
        else if p.burst_max_micros > 0L && requested_micros > p.burst_max_micros then (
          let reason =
            Printf.sprintf "Single-call burst anomaly (%Ld > %Ld ZUSD micros)" requested_micros
              p.burst_max_micros
          in
          ignore (trip_breaker bank target_id reason);
          Error (Core_error.make Circuit_breaker_open reason))
        else Ok breaker

(** Reserve OpenRouter ZUSD in escrow prior to forwarding call. *)
let reserve_openrouter bank ~citizen_id ~group_id ~estimated_cost_micros ~model_id =
  if estimated_cost_micros <= 0L then
    Error (Core_error.make Invalid_argument "Estimated OpenRouter cost must be positive")
  else
    match check_policy_and_trip bank citizen_id estimated_cost_micros with
    | Error e -> Error e
    | Ok breaker -> (
        let group_check =
          if String.trim group_id = "" then Ok ()
          else
            match check_policy_and_trip bank group_id estimated_cost_micros with
            | Ok _ -> Ok ()
            | Error e -> Error e
        in
        match group_check with
        | Error e -> Error e
        | Ok () ->
            let res_id = next_id bank "orres" in
            let escrow_acct = Printf.sprintf "ESCROW:OR:%s" res_id in
            match
              transfer bank ~kind:"ESCROW_HOLD" ~from_account_id:citizen_id
                ~to_account_id:escrow_acct ~currency:Zusd ~amount_micros:estimated_cost_micros
                ~memo:(Printf.sprintf "OpenRouter reserve (%s)" model_id)
                ~reference_id:res_id ~allow_overdraft:false
            with
            | Error e -> Error e
            | Ok _tx ->
                let reservation =
                  {
                    reservation_id = res_id;
                    citizen_id;
                    model_id;
                    reserved_micros = estimated_cost_micros;
                    settled = false;
                    created_at_ms = now_ms ();
                  }
                in
                Hashtbl.replace bank.reservations res_id reservation;
                Ok (reservation, breaker))

(** Settle exact OpenRouter usage from escrow, refunding unused reserve or debiting overrun. *)
let settle_openrouter bank ~reservation_id ~group_id ~actual_cost_micros =
  if actual_cost_micros < 0L then
    Error (Core_error.make Invalid_argument "Actual OpenRouter cost cannot be negative")
  else
    match Hashtbl.find_opt bank.reservations reservation_id with
    | None -> Error (Core_error.make Not_found "OpenRouter reservation not found")
    | Some r when r.settled ->
        Error (Core_error.make Conflict "OpenRouter reservation already settled")
    | Some r ->
        let escrow_acct = Printf.sprintf "ESCROW:OR:%s" r.reservation_id in
        let lines =
          if actual_cost_micros = 0L then
            [
              { account_id = escrow_acct; currency = Zusd; delta_micros = Int64.neg r.reserved_micros };
              { account_id = r.citizen_id; currency = Zusd; delta_micros = r.reserved_micros };
            ]
          else if actual_cost_micros <= r.reserved_micros then
            let refund = Int64.sub r.reserved_micros actual_cost_micros in
            let base =
              [
                { account_id = escrow_acct; currency = Zusd; delta_micros = Int64.neg r.reserved_micros };
                { account_id = openrouter_sink; currency = Zusd; delta_micros = actual_cost_micros };
              ]
            in
            if refund > 0L then
              base @ [ { account_id = r.citizen_id; currency = Zusd; delta_micros = refund } ]
            else base
          else
            let overrun = Int64.sub actual_cost_micros r.reserved_micros in
            [
              { account_id = escrow_acct; currency = Zusd; delta_micros = Int64.neg r.reserved_micros };
              { account_id = r.citizen_id; currency = Zusd; delta_micros = Int64.neg overrun };
              { account_id = openrouter_sink; currency = Zusd; delta_micros = actual_cost_micros };
            ]
        in
        let res =
          post_journal bank ~kind:"OPENROUTER_SPEND"
            ~memo:(Printf.sprintf "OpenRouter settlement (%s)" r.model_id)
            ~reference_id:r.reservation_id ~lines
        in
        Result.map
          (fun tx ->
            r.settled <- true;
            let b = get_or_create_breaker bank r.citizen_id in
            b.daily_spent_micros <- Int64.add b.daily_spent_micros actual_cost_micros;
            b.monthly_spent_micros <- Int64.add b.monthly_spent_micros actual_cost_micros;
            if String.trim group_id <> "" then (
              let gb = get_or_create_breaker bank group_id in
              gb.daily_spent_micros <- Int64.add gb.daily_spent_micros actual_cost_micros;
              gb.monthly_spent_micros <- Int64.add gb.monthly_spent_micros actual_cost_micros);
            tx)
          res

let verify_global_ledger_invariants bank =
  List.for_all
    (fun (tx : journal_tx) ->
      let sums = Hashtbl.create 4 in
      List.iter
        (fun (l : ledger_line) ->
          let c = Currency.to_string l.currency in
          let prev = Option.value (Hashtbl.find_opt sums c) ~default:0L in
          Hashtbl.replace sums c (Int64.add prev l.delta_micros))
        tx.lines;
      Hashtbl.fold (fun _ v acc -> acc && v = 0L) sums true)
    bank.ledger_rev

let recent_ledger bank ~limit =
  let rec take n acc = function
    | [] -> List.rev acc
    | _ when n <= 0 -> List.rev acc
    | x :: xs -> take (n - 1) (x :: acc) xs
  in
  take (if limit <= 0 then 50 else limit) [] bank.ledger_rev

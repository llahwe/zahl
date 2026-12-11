(** zahl-be-core: Persistent OCaml 5 (Eio) Institutional Engine Daemon.
    Listens on a Unix Domain Socket (ZAHL_CORE_SOCKET, default /tmp/zahl-core.sock)
    speaking 4-byte big-endian length-prefixed Protobuf (zahl.v1.CoreRequest -> CoreResponse),
    with durable append-only binary WAL replay across restarts. *)

open Zahl_engine

let read_u32_be (buf : bytes) =
  let b0 = Char.code (Bytes.get buf 0) in
  let b1 = Char.code (Bytes.get buf 1) in
  let b2 = Char.code (Bytes.get buf 2) in
  let b3 = Char.code (Bytes.get buf 3) in
  (b0 lsl 24) lor (b1 lsl 16) lor (b2 lsl 8) lor b3

let write_u32_be n =
  let b = Bytes.create 4 in
  Bytes.set b 0 (Char.chr ((n lsr 24) land 0xff));
  Bytes.set b 1 (Char.chr ((n lsr 16) land 0xff));
  Bytes.set b 2 (Char.chr ((n lsr 8) land 0xff));
  Bytes.set b 3 (Char.chr (n land 0xff));
  b

let is_mutating_request (raw : bytes) =
  try
    let req = Zahl_proto.Ipc.decode_pb_core_request (Pbrt.Decoder.of_bytes raw) in
    match req.payload with
    | Some (Ping | List_citizens | Get_balance _ | Check_blob_access _ | List_ledger _ | List_court_cases _)
    | None -> false
    | Some _ -> true
  with _ -> false

let append_wal wal_path (frame : bytes) =
  let fd = Unix.openfile wal_path [ Unix.O_WRONLY; Unix.O_CREAT; Unix.O_APPEND ] 0o600 in
  Fun.protect
    ~finally:(fun () -> Unix.close fd)
    (fun () ->
      let len_hdr = write_u32_be (Bytes.length frame) in
      ignore (Unix.write fd len_hdr 0 4);
      ignore (Unix.write fd frame 0 (Bytes.length frame)))

let replay_wal soc wal_path =
  if Sys.file_exists wal_path then (
    let ic = open_in_bin wal_path in
    let count = ref 0 in
    Fun.protect
      ~finally:(fun () -> close_in ic)
      (fun () ->
        let rec loop () =
          let hdr = Bytes.create 4 in
          match really_input ic hdr 0 4 with
          | exception End_of_file -> ()
          | () ->
              let n = read_u32_be hdr in
              let frame = Bytes.create n in
              really_input ic frame 0 n;
              ignore (Rpc_dispatch.handle_frame soc frame);
              incr count;
              loop ()
        in
        loop ());
    Printf.eprintf "[zahl-be-core] Replayed %d WAL frames from %s\n%!" !count wal_path)

let handle_connection soc wal_path mutex flow _addr =
  let reader = Eio.Buf_read.of_flow ~max_size:(16 * 1024 * 1024) flow in
  let rec loop () =
    match Eio.Buf_read.take 4 reader with
    | exception End_of_file -> ()
    | hdr ->
        let len = read_u32_be (Bytes.of_string hdr) in
        if len <= 0 || len > 16 * 1024 * 1024 then ()
        else
          let body_str = Eio.Buf_read.take len reader in
          let req_bytes = Bytes.of_string body_str in
          let resp_bytes =
            Eio.Mutex.use_rw ~protect:true mutex (fun () ->
                let resp = Rpc_dispatch.handle_frame soc req_bytes in
                if is_mutating_request req_bytes then append_wal wal_path req_bytes;
                resp)
          in
          let out_hdr = Bytes.to_string (write_u32_be (Bytes.length resp_bytes)) in
          Eio.Flow.copy_string (out_hdr ^ Bytes.to_string resp_bytes) flow;
          loop ()
  in
  try loop ()
  with exn ->
    Printf.eprintf "[zahl-be-core] Client connection closed: %s\n%!" (Printexc.to_string exn)

let () =
  let socket_path =
    Option.value (Sys.getenv_opt "ZAHL_CORE_SOCKET") ~default:"/tmp/zahl-core.sock"
  in
  let wal_path =
    Option.value (Sys.getenv_opt "ZAHL_CORE_WAL") ~default:"/tmp/zahl-core.wal"
  in
  if Sys.file_exists socket_path then Unix.unlink socket_path;
  let soc = Society.create () in
  replay_wal soc wal_path;
  let mutex = Eio.Mutex.create () in
  Eio_main.run @@ fun env ->
  Eio.Switch.run @@ fun sw ->
  let net = Eio.Stdenv.net env in
  let sock = Eio.Net.listen net ~sw ~reuse_addr:true ~backlog:128 (`Unix socket_path) in
  Unix.chmod socket_path 0o600;
  Printf.eprintf "[zahl-be-core] OCaml 5 institutional engine listening on %s\n%!" socket_path;
  let rec accept_loop () =
    Eio.Net.accept_fork ~sw sock
      ~on_error:(fun exn ->
        Printf.eprintf "[zahl-be-core] Accept error: %s\n%!" (Printexc.to_string exn))
      (handle_connection soc wal_path mutex);
    accept_loop ()
  in
  accept_loop ()

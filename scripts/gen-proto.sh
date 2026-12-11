#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROTO_DIR="$ROOT_DIR/proto"
OCAML_OUT="$ROOT_DIR/core/lib/proto"

mkdir -p "$OCAML_OUT"
rm -f "$OCAML_OUT"/*_pb.ml "$OCAML_OUT"/*_pb.mli "$OCAML_OUT"/*_types.ml "$OCAML_OUT"/*_types.mli

eval "$(opam env)"

for f in common.proto bank.proto society.proto market.proto court.proto ipc.proto; do
  ocaml-protoc \
    -I "$PROTO_DIR" \
    --ml_out "$OCAML_OUT" \
    --binary \
    --make \
    "$PROTO_DIR/zahl/v1/$f"
done

echo "Generated OCaml Protobuf bindings in $OCAML_OUT"

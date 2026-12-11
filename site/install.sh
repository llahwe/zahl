#!/usr/bin/env bash
# Zahl One-Line Installer — https://zahl.ai/install.sh
# Installs the `zahl` Rust CLI/TUI, fetches the bundled quantized open-source
# local LLM (Qwen2.5-1.5B-Instruct, or 0.5B fallback on <8GB RAM hosts),
# and launches the guided 8-step `zahl init` onboarding wizard.
set -euo pipefail

ZAHL_REPO="${ZAHL_REPO:-https://github.com/llahwe/zahl.git}"
INSTALL_BIN_DIR="${HOME}/.local/bin"
SHARE_DIR="${HOME}/.local/share/zahl"
MODELS_DIR="${SHARE_DIR}/models"
SRC_DIR="${SHARE_DIR}/src"

mkdir -p "$INSTALL_BIN_DIR" "$MODELS_DIR"

echo "◈ Installing Zahl (Personalized Recursive Agent Society)..."

# Detect available RAM to select optimal bundled local open-source LLM
TOTAL_RAM_GB=8
if [[ -r /proc/meminfo ]]; then
  KB="$(awk '/MemTotal/ {print $2}' /proc/meminfo || echo 8388608)"
  TOTAL_RAM_GB="$((KB / 1048576))"
elif command -v sysctl >/dev/null 2>&1; then
  BYTES="$(sysctl -n hw.memsize 2>/dev/null || echo 8589934592)"
  TOTAL_RAM_GB="$((BYTES / 1073741824))"
fi

if (( TOTAL_RAM_GB < 8 )); then
  MODEL_FILE="qwen2.5-0.5b-instruct-q4_k_m.gguf"
  MODEL_URL="https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf"
else
  MODEL_FILE="qwen2.5-1.5b-instruct-q4_k_m.gguf"
  MODEL_URL="https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf"
fi

# 1. Install `zahl` CLI binary (from local source build if release artifact unavailable)
if [[ ! -x "${INSTALL_BIN_DIR}/zahl" ]]; then
  if [[ ! -d "$SRC_DIR/.git" ]]; then
    echo "  -> Cloning ${ZAHL_REPO}..."
    git clone --depth 1 "$ZAHL_REPO" "$SRC_DIR"
  else
    echo "  -> Updating existing checkout in ${SRC_DIR}..."
    git -C "$SRC_DIR" pull --ff-only
  fi
  if ! command -v cargo >/dev/null 2>&1; then
    echo "  -> Rust toolchain not found; installing rustup..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    export PATH="${HOME}/.cargo/bin:${PATH}"
  fi
  echo "  -> Building zahl CLI/TUI (release)..."
  cargo build --release --manifest-path "${SRC_DIR}/Cargo.toml" -p zahl-cli
  cp "${SRC_DIR}/target/release/zahl" "${INSTALL_BIN_DIR}/zahl"
  chmod +x "${INSTALL_BIN_DIR}/zahl"
fi

# 2. Download bundled local open-source LLM (opt-out with ZAHL_SKIP_MODEL=1)
if [[ "${ZAHL_SKIP_MODEL:-0}" != "1" && ! -f "${MODELS_DIR}/${MODEL_FILE}" ]]; then
  echo "  -> Fetching bundled local LLM (${MODEL_FILE})..."
  curl -fL --progress-bar "$MODEL_URL" -o "${MODELS_DIR}/${MODEL_FILE}.part" \
    && mv "${MODELS_DIR}/${MODEL_FILE}.part" "${MODELS_DIR}/${MODEL_FILE}" \
    || echo "  [warn] Model fetch skipped; embedded Zahl Docs Guardrail remains active."
fi

export PATH="${INSTALL_BIN_DIR}:${PATH}"
echo ""
echo "✓ Zahl installed to ${INSTALL_BIN_DIR}/zahl"
echo "  Ensure ${INSTALL_BIN_DIR} is on your PATH, then run:"
echo "    zahl init"
echo ""

if [[ -t 0 && -t 1 && "${ZAHL_NO_AUTO_INIT:-0}" != "1" ]]; then
  exec "${INSTALL_BIN_DIR}/zahl" init
fi

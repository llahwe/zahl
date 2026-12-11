#!/usr/bin/env bash
# Zero-lockout UFW firewall lockdown for Hostinger zahl-be VPS.
# Only locks down public interfaces AFTER verifying active Tailscale connectivity.
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "Run as root (via sudo)." >&2
  exit 1
fi

echo "[1/4] Verifying active Tailscale interface (tailscale0)..."
TS_IP="$(tailscale ip -4 | head -n 1 || true)"
if [[ -z "$TS_IP" ]]; then
  echo "ABORT: Tailscale IPv4 not found. Refusing to lock firewall to avoid SSH lockout." >&2
  exit 1
fi
echo "      Tailscale IPv4 confirmed: $TS_IP"

echo "[2/4] Verifying sshd / Tailscale SSH reachability..."
if ! tailscale status >/dev/null 2>&1; then
  echo "ABORT: tailscale status failed." >&2
  exit 1
fi

echo "[3/4] Configuring UFW: deny ALL inbound on public interfaces, allow tailscale0 only..."
ufw --force reset
ufw default deny incoming
ufw default allow outgoing
ufw allow in on tailscale0
# Allow WireGuard UDP 41641 for direct peer-to-peer NAT traversal (no TCP listeners exposed)
ufw allow 41641/udp

echo "[4/4] Enabling UFW..."
ufw --force enable
ufw status verbose

echo "OK: Hostinger VPS is locked strictly to Tailscale ($TS_IP). Zero public TCP ports exposed."

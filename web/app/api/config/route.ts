import { NextResponse } from "next/server";

/** Exposes non-secret runtime metadata (WS base URL for live Chrome CDP canvas) to zahl-fe. */
export async function GET() {
  const backend = (process.env.ZAHL_BACKEND_URL || "http://127.0.0.1:8420").replace(/\/$/, "");
  const wsBase = backend.replace(/^http/, "ws");
  return NextResponse.json({
    ok: true,
    backend_url: backend,
    ws_base: wsBase,
    tailscale_protected: backend.includes(".ts.net") || backend.includes("100."),
  });
}

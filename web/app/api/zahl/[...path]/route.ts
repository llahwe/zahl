import { NextRequest, NextResponse } from "next/server";

const BACKEND_URL = (process.env.ZAHL_BACKEND_URL || "http://127.0.0.1:8420").replace(/\/$/, "");
const BEARER_TOKEN = process.env.ZAHL_BEARER_TOKEN || "";

async function proxy(req: NextRequest, pathSegments: string[]) {
  const subpath = pathSegments.join("/");
  const search = req.nextUrl.search || "";
  const target = `${BACKEND_URL}/${subpath}${search}`;

  const headers = new Headers();
  const ct = req.headers.get("content-type");
  if (ct) headers.set("content-type", ct);
  const actor = req.headers.get("x-zahl-actor");
  if (actor) headers.set("x-zahl-actor", actor);
  if (BEARER_TOKEN) {
    headers.set("authorization", `Bearer ${BEARER_TOKEN}`);
  }

  const init: RequestInit = {
    method: req.method,
    headers,
    cache: "no-store",
  };
  if (req.method !== "GET" && req.method !== "HEAD") {
    init.body = await req.text();
  }

  try {
    const upstream = await fetch(target, init);
    const body = await upstream.text();
    return new NextResponse(body, {
      status: upstream.status,
      headers: {
        "content-type": upstream.headers.get("content-type") || "application/json",
      },
    });
  } catch (err) {
    return NextResponse.json(
      { ok: false, error: `Backend unreachable at ${BACKEND_URL}: ${String(err)}` },
      { status: 502 }
    );
  }
}

export async function GET(req: NextRequest, ctx: { params: Promise<{ path: string[] }> }) {
  const { path } = await ctx.params;
  return proxy(req, path);
}

export async function POST(req: NextRequest, ctx: { params: Promise<{ path: string[] }> }) {
  const { path } = await ctx.params;
  return proxy(req, path);
}

export async function DELETE(req: NextRequest, ctx: { params: Promise<{ path: string[] }> }) {
  const { path } = await ctx.params;
  return proxy(req, path);
}

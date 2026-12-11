"use client";

import React, { useEffect, useRef, useState } from "react";

export interface BrowserSession {
  session_id: string;
  citizen_id: string;
  current_url: string;
  viewport_width: number;
  viewport_height: number;
  human_takeover: boolean;
  cdp_connected: boolean;
  frame_seq: number;
}

interface ScreencastFrame {
  session_id: string;
  seq: number;
  url: string;
  mime_type: string;
  data_base64: string;
  human_takeover: boolean;
}

interface Props {
  session: BrowserSession;
  wsBase: string;
  onRefresh: () => void;
}

export default function ChromeLiveTile({ session, wsBase, onRefresh }: Props) {
  const [frame, setFrame] = useState<ScreencastFrame | null>(null);
  const [urlInput, setUrlInput] = useState(session.current_url);
  const [wsConnected, setWsConnected] = useState(false);
  const wsRef = useRef<WebSocket | null>(null);

  useEffect(() => {
    setUrlInput(session.current_url);
  }, [session.current_url]);

  useEffect(() => {
    if (!wsBase) return;
    const ws = new WebSocket(`${wsBase}/api/v1/browser/sessions/${session.session_id}/ws`);
    wsRef.current = ws;
    ws.onopen = () => setWsConnected(true);
    ws.onclose = () => setWsConnected(false);
    ws.onmessage = (ev) => {
      try {
        const f = JSON.parse(ev.data) as ScreencastFrame;
        setFrame(f);
      } catch {
        // ignore non-json frames
      }
    };
    return () => {
      ws.close();
      wsRef.current = null;
    };
  }, [wsBase, session.session_id]);

  async function toggleTakeover() {
    await fetch(`/api/zahl/api/v1/browser/sessions/${session.session_id}/takeover`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ enabled: !session.human_takeover }),
    });
    onRefresh();
  }

  async function navigate(e: React.FormEvent) {
    e.preventDefault();
    if (wsRef.current && wsRef.current.readyState === WebSocket.OPEN) {
      wsRef.current.send(JSON.stringify({ type: "navigate", url: urlInput }));
    } else {
      await fetch(`/api/zahl/api/v1/browser/sessions/${session.session_id}/navigate`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ url: urlInput, is_human: true }),
      });
    }
    onRefresh();
  }

  async function closeSession() {
    await fetch(`/api/zahl/api/v1/browser/sessions/${session.session_id}`, {
      method: "DELETE",
    });
    onRefresh();
  }

  function handleCanvasClick(e: React.MouseEvent<HTMLDivElement>) {
    if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const x = ((e.clientX - rect.left) / rect.width) * session.viewport_width;
    const y = ((e.clientY - rect.top) / rect.height) * session.viewport_height;
    wsRef.current.send(
      JSON.stringify({ type: "mouse", action: "mousePressed", x, y, button: "left" })
    );
    wsRef.current.send(
      JSON.stringify({ type: "mouse", action: "mouseReleased", x, y, button: "left" })
    );
  }

  const takeoverActive = frame ? frame.human_takeover : session.human_takeover;

  return (
    <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
        <div>
          <div className="mono" style={{ fontSize: 12, color: "var(--accent)" }}>
            {session.session_id} · Citizen {session.citizen_id}
          </div>
          <div style={{ display: "flex", gap: 6, marginTop: 4 }}>
            <span className={`badge ${takeoverActive ? "err" : "ok"}`}>
              {takeoverActive ? "Human Takeover" : "Agent Active"}
            </span>
            <span className={`badge ${wsConnected ? "ok" : "warn"}`}>
              {wsConnected ? `Live Stream #${frame?.seq ?? session.frame_seq}` : "Connecting WS"}
            </span>
          </div>
        </div>
        <div style={{ display: "flex", gap: 6 }}>
          <button onClick={toggleTakeover} className={takeoverActive ? "primary" : ""}>
            {takeoverActive ? "Release to Agent" : "Take Over"}
          </button>
          <button onClick={closeSession} className="danger">
            Close
          </button>
        </div>
      </div>

      <form onSubmit={navigate} style={{ display: "flex", gap: 6 }}>
        <input
          value={urlInput}
          onChange={(e) => setUrlInput(e.target.value)}
          placeholder="https://..."
        />
        <button type="submit">Go</button>
      </form>

      <div
        onClick={handleCanvasClick}
        title="Click anywhere to forward live CDP mouse events"
        style={{
          borderRadius: 8,
          overflow: "hidden",
          border: `1px solid ${takeoverActive ? "var(--crimson)" : "var(--border)"}`,
          background: "#050911",
          aspectRatio: "16 / 9",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          cursor: "crosshair",
        }}
      >
        {frame ? (
          // eslint-disable-next-line @next/next/no-img-element
          <img
            src={`data:${frame.mime_type};base64,${frame.data_base64}`}
            alt={`Live Chrome stream ${session.session_id}`}
            style={{ width: "100%", height: "100%", objectFit: "contain" }}
          />
        ) : (
          <span style={{ color: "var(--muted)", fontSize: 13 }}>
            Awaiting live CDP screencast frame from zahl-be...
          </span>
        )}
      </div>
    </div>
  );
}

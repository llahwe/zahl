"use client";

import React, { useCallback, useEffect, useState } from "react";
import ChromeLiveTile, { BrowserSession } from "./components/ChromeLiveTile";

type TabId = "society" | "bank" | "court" | "market" | "chrome" | "comms";

interface HealthData {
  ok: boolean;
  gateway_version?: string;
  core_version?: string;
  citizen_count?: number;
  ledger_tx_count?: number;
  error?: string;
}

interface Citizen {
  citizen_id: string;
  handle: string;
  display_name: string;
  group_id: string;
  parent_citizen_id: string;
}

interface LedgerTx {
  tx_id: string;
  kind: string;
  memo: string;
  reference_id: string;
  lines: { account_id: string; currency: string; delta_micros: number }[];
}

interface CourtCase {
  case_id: string;
  kind: string;
  plaintiff_id: string;
  defendant_id: string;
  tier: number;
  status: number;
  ruling: number;
  evidence_summary: string;
}

export default function ZahlStudioPage() {
  const [tab, setTab] = useState<TabId>("society");
  const [health, setHealth] = useState<HealthData>({ ok: false });
  const [wsBase, setWsBase] = useState("ws://127.0.0.1:8420");
  const [tailscaleProtected, setTailscaleProtected] = useState(false);

  const [citizens, setCitizens] = useState<Citizen[]>([]);
  const [ledger, setLedger] = useState<LedgerTx[]>([]);
  const [cases, setCases] = useState<CourtCase[]>([]);
  const [sessions, setSessions] = useState<BrowserSession[]>([]);
  const [toast, setToast] = useState<string>("");

  // Forms
  const [newHandle, setNewHandle] = useState("");
  const [newName, setNewName] = useState("");
  const [newSeedUsd, setNewSeedUsd] = useState("5.00");
  const [newPrompt, setNewPrompt] = useState("Construct verified harnesses for knowledge work.");

  const [browserCitizenId, setBrowserCitizenId] = useState("");
  const [browserUrl, setBrowserUrl] = useState("https://zahl.ai");

  const [artifactTitle, setArtifactTitle] = useState("SEO Research Harness v1");
  const [artifactCreator, setArtifactCreator] = useState("");
  const [artifactCopies, setArtifactCopies] = useState("1");
  const [artifactVis, setArtifactVis] = useState("OPAQUE_EXECUTABLE");
  const [artifactBody, setArtifactBody] = useState("# Proprietary Zahl Harness\nversion: 1");

  const [commsChannel, setCommsChannel] = useState("general");
  const [commsSender, setCommsSender] = useState("SUPERADMIN");
  const [commsBody, setCommsBody] = useState("");

  const refreshAll = useCallback(async () => {
    try {
      const [hRes, cRes, lRes, kRes, bRes] = await Promise.all([
        fetch("/api/zahl/health"),
        fetch("/api/zahl/api/v1/citizens"),
        fetch("/api/zahl/api/v1/bank/ledger?limit=30"),
        fetch("/api/zahl/api/v1/court/cases"),
        fetch("/api/zahl/api/v1/browser/sessions"),
      ]);
      const h = (await hRes.json()) as HealthData;
      setHealth(h);
      if (h.ok) {
        const c = await cRes.json();
        const l = await lRes.json();
        const k = await kRes.json();
        const b = await bRes.json();
        setCitizens(c.citizens || []);
        setLedger(l.txs || []);
        setCases(k.cases || []);
        setSessions(b.sessions || []);
      }
    } catch (e) {
      setHealth({ ok: false, error: String(e) });
    }
  }, []);

  useEffect(() => {
    fetch("/api/config")
      .then((r) => r.json())
      .then((d) => {
        if (d.ws_base) setWsBase(d.ws_base);
        setTailscaleProtected(Boolean(d.tailscale_protected));
      })
      .catch(() => {});
    refreshAll();
  }, [refreshAll]);

  async function handleCreateCitizen(e: React.FormEvent) {
    e.preventDefault();
    const micros = Math.round(parseFloat(newSeedUsd || "0") * 1_000_000);
    const res = await fetch("/api/zahl/api/v1/citizens", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        handle: newHandle,
        display_name: newName || newHandle,
        group_id: "default",
        system_prompt: newPrompt,
        initial_zusd_micros: micros,
      }),
    });
    const d = await res.json();
    setToast(d.ok ? `Provisioned citizen @${d.handle} (${d.citizen_id})` : `Error: ${d.error}`);
    if (d.ok) {
      setNewHandle("");
      setNewName("");
      refreshAll();
    }
  }

  async function handleRunPolicePatrol() {
    const res = await fetch("/api/zahl/api/v1/police/patrol", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({}),
    });
    const d = await res.json();
    setToast(
      d.ok
        ? `Police Patrol scanned ${(d.reports || []).length} citizens.`
        : `Patrol error: ${d.error}`
    );
    refreshAll();
  }

  async function handleHitlOverride(caseId: string, ruling: string) {
    const res = await fetch(`/api/zahl/api/v1/court/cases/${caseId}/hitl-override`, {
      method: "POST",
      headers: { "content-type": "application/json", "x-zahl-actor": "SUPERADMIN" },
      body: JSON.stringify({ ruling, rationale: "Superadmin ruling from zahl-fe Studio" }),
    });
    const d = await res.json();
    setToast(d.ok ? `Case ${caseId} overridden with ${ruling}` : `Override error: ${d.error}`);
    refreshAll();
  }

  async function handleMintArtifact(e: React.FormEvent) {
    e.preventDefault();
    const creator = artifactCreator || citizens[0]?.citizen_id || "";
    const res = await fetch("/api/zahl/api/v1/blobs", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        creator_id: creator,
        title: artifactTitle,
        kind: "HARNESS",
        content_base64: btoa(unescape(encodeURIComponent(artifactBody))),
        max_copies: parseInt(artifactCopies, 10) || 1,
        visibility: artifactVis,
      }),
    });
    const d = await res.json();
    setToast(
      d.ok
        ? `Minted k=${d.max_copies} artifact ${d.artifact_id} (SHA256 ${String(d.sha256).slice(0, 12)}...)`
        : `Mint error: ${d.error}`
    );
    refreshAll();
  }

  async function handleOpenBrowser(e: React.FormEvent) {
    e.preventDefault();
    const cid = browserCitizenId || citizens[0]?.citizen_id || "SUPERADMIN";
    const res = await fetch("/api/zahl/api/v1/browser/sessions", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        citizen_id: cid,
        url: browserUrl,
        viewport_width: 1280,
        viewport_height: 720,
      }),
    });
    const d = await res.json();
    setToast(d.ok ? `Launched Chrome session ${d.session.session_id}` : `Error: ${d.error}`);
    refreshAll();
  }

  async function handleSendComms(e: React.FormEvent) {
    e.preventDefault();
    const res = await fetch("/api/zahl/api/v1/comms/messages", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        channel_id: commsChannel,
        channel_name: `#${commsChannel}`,
        channel_kind: "PUBLIC_CHANNEL",
        sender_id: commsSender,
        body: commsBody,
      }),
    });
    const d = await res.json();
    setToast(d.ok ? `Sent message ${d.message_id} to #${commsChannel}` : `Error: ${d.error}`);
    if (d.ok) setCommsBody("");
  }

  const tabs: { id: TabId; label: string }[] = [
    { id: "society", label: `Society (${citizens.length})` },
    { id: "bank", label: `Central Bank (${ledger.length})` },
    { id: "court", label: `Court & Police (${cases.length})` },
    { id: "market", label: "Marketplace & k-Copy" },
    { id: "chrome", label: `Live Chrome (${sessions.length})` },
    { id: "comms", label: "Comms Network" },
  ];

  return (
    <div style={{ maxWidth: 1320, margin: "0 auto", padding: "20px 24px 48px" }}>
      {/* Top Studio Header */}
      <header
        className="card"
        style={{
          display: "flex",
          flexWrap: "wrap",
          justifyContent: "space-between",
          alignItems: "center",
          gap: 12,
          marginBottom: 18,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
          <div
            style={{
              width: 38,
              height: 38,
              borderRadius: 10,
              background: "linear-gradient(135deg, #38bdf8, #10b981)",
              color: "#031018",
              fontWeight: 900,
              fontSize: 20,
              display: "grid",
              placeItems: "center",
            }}
          >
            Z
          </div>
          <div>
            <div style={{ fontWeight: 800, fontSize: 18, letterSpacing: "0.02em" }}>
              Zahl Studio
            </div>
            <div style={{ fontSize: 12, color: "var(--muted)" }}>
              Personalized Recursive Agent Society · Server-Side Tailscale BFF
            </div>
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <span className={`badge ${health.ok ? "ok" : "err"}`}>
            {health.ok ? `Online · ${health.core_version}` : "Backend Offline"}
          </span>
          <span className={`badge ${tailscaleProtected ? "ok" : "warn"}`}>
            {tailscaleProtected ? "Tailscale VPN" : "Local Dev Loopback"}
          </span>
          <button onClick={refreshAll}>Refresh</button>
        </div>
      </header>

      {toast && (
        <div
          className="card"
          style={{
            marginBottom: 14,
            borderColor: "var(--accent)",
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
            padding: "10px 14px",
            fontSize: 13,
          }}
        >
          <span>{toast}</span>
          <button onClick={() => setToast("")} style={{ padding: "4px 10px" }}>
            Dismiss
          </button>
        </div>
      )}

      {/* Navigation Tabs */}
      <nav style={{ display: "flex", gap: 8, flexWrap: "wrap", marginBottom: 18 }}>
        {tabs.map((t) => (
          <button
            key={t.id}
            onClick={() => setTab(t.id)}
            className={tab === t.id ? "primary" : ""}
          >
            {t.label}
          </button>
        ))}
      </nav>

      {/* TAB 1: Society & Citizens */}
      {tab === "society" && (
        <div style={{ display: "grid", gridTemplateColumns: "1.4fr 1fr", gap: 16 }}>
          <div className="card">
            <h2 style={{ marginTop: 0, fontSize: 16 }}>Citizens & Lineage</h2>
            {citizens.length === 0 ? (
              <p style={{ color: "var(--muted)", fontSize: 13 }}>
                No citizens provisioned yet. Create a genesis citizen on the right.
              </p>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {citizens.map((c) => (
                  <div
                    key={c.citizen_id}
                    style={{
                      padding: 12,
                      borderRadius: 10,
                      background: "var(--panel-2)",
                      border: "1px solid var(--border)",
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                    }}
                  >
                    <div>
                      <div style={{ fontWeight: 700 }}>
                        @{c.handle}{" "}
                        <span style={{ color: "var(--muted)", fontWeight: 400 }}>
                          ({c.display_name})
                        </span>
                      </div>
                      <div className="mono" style={{ fontSize: 12, color: "var(--muted)" }}>
                        {c.citizen_id} · group={c.group_id}
                      </div>
                    </div>
                    <span className={`badge ${c.parent_citizen_id ? "warn" : "ok"}`}>
                      {c.parent_citizen_id ? `Fork of ${c.parent_citizen_id}` : "Genesis"}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </div>

          <form className="card" onSubmit={handleCreateCitizen} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <h2 style={{ marginTop: 0, fontSize: 16 }}>Provision Genesis Citizen</h2>
            <input
              required
              placeholder="Handle (e.g. architect)"
              value={newHandle}
              onChange={(e) => setNewHandle(e.target.value)}
            />
            <input
              placeholder="Display Name"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
            />
            <input
              type="number"
              step="0.50"
              placeholder="Initial ZUSD (USD)"
              value={newSeedUsd}
              onChange={(e) => setNewSeedUsd(e.target.value)}
            />
            <textarea
              rows={3}
              value={newPrompt}
              onChange={(e) => setNewPrompt(e.target.value)}
              placeholder="Citizen Soul / System Prompt"
            />
            <button type="submit" className="primary">
              Create Citizen
            </button>
          </form>
        </div>
      )}

      {/* TAB 2: Central Bank & Ledger */}
      {tab === "bank" && (
        <div className="card">
          <h2 style={{ marginTop: 0, fontSize: 16 }}>
            Central Bank — Append-Only Double-Entry Ledger
          </h2>
          {ledger.length === 0 ? (
            <p style={{ color: "var(--muted)", fontSize: 13 }}>No transactions yet.</p>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {ledger.map((tx) => (
                <div
                  key={tx.tx_id}
                  style={{
                    padding: 10,
                    borderRadius: 8,
                    background: "var(--panel-2)",
                    border: "1px solid var(--border)",
                  }}
                >
                  <div style={{ display: "flex", justifyContent: "space-between", fontSize: 13 }}>
                    <span className="mono" style={{ color: "var(--accent)" }}>
                      {tx.tx_id} · [{tx.kind}]
                    </span>
                    <span style={{ color: "var(--muted)" }}>{tx.memo}</span>
                  </div>
                  <div className="mono" style={{ fontSize: 12, marginTop: 6, color: "#cbd5e1" }}>
                    {tx.lines.map((l, idx) => (
                      <span key={idx} style={{ marginRight: 14 }}>
                        {l.account_id}:{" "}
                        <strong style={{ color: l.delta_micros > 0 ? "#34d399" : "#f87171" }}>
                          {l.delta_micros > 0 ? "+" : ""}
                          {(l.delta_micros / 1_000_000).toFixed(4)} {l.currency}
                        </strong>
                      </span>
                    ))}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {/* TAB 3: Court & Police */}
      {tab === "court" && (
        <div className="card">
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 12 }}>
            <h2 style={{ margin: 0, fontSize: 16 }}>3-Tier Court Docket & Police Enforcement</h2>
            <button onClick={handleRunPolicePatrol} className="primary">
              Run Police Contraband Patrol
            </button>
          </div>
          {cases.length === 0 ? (
            <p style={{ color: "var(--muted)", fontSize: 13 }}>Court docket is clear.</p>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              {cases.map((cs) => (
                <div
                  key={cs.case_id}
                  style={{
                    padding: 12,
                    borderRadius: 10,
                    background: "var(--panel-2)",
                    border: "1px solid var(--border)",
                  }}
                >
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                    <div className="mono" style={{ fontWeight: 700, color: "var(--amber)" }}>
                      {cs.case_id} · {cs.kind} ({cs.plaintiff_id} vs {cs.defendant_id})
                    </div>
                    <div style={{ display: "flex", gap: 6 }}>
                      <button onClick={() => handleHitlOverride(cs.case_id, "APPROVE_FULL")}>
                        Approve Full
                      </button>
                      <button onClick={() => handleHitlOverride(cs.case_id, "REFUND_ESCROW")}>
                        Refund Escrow
                      </button>
                      <button
                        onClick={() => handleHitlOverride(cs.case_id, "FINE_AND_SEIZE")}
                        className="danger"
                      >
                        Fine &amp; Seize
                      </button>
                    </div>
                  </div>
                  <div style={{ fontSize: 12, color: "var(--muted)", marginTop: 6 }}>
                    {cs.evidence_summary}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {/* TAB 4: Marketplace & k-Copy */}
      {tab === "market" && (
        <form className="card" onSubmit={handleMintArtifact} style={{ maxWidth: 680, display: "flex", flexDirection: "column", gap: 10 }}>
          <h2 style={{ marginTop: 0, fontSize: 16 }}>Mint Scarce k-Copy Digital Artifact</h2>
          <input
            placeholder="Creator Citizen ID (defaults to first citizen)"
            value={artifactCreator}
            onChange={(e) => setArtifactCreator(e.target.value)}
          />
          <input
            required
            placeholder="Artifact Title"
            value={artifactTitle}
            onChange={(e) => setArtifactTitle(e.target.value)}
          />
          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
            <input
              type="number"
              min="0"
              value={artifactCopies}
              onChange={(e) => setArtifactCopies(e.target.value)}
              placeholder="Strict k copies (0 = unlimited public)"
            />
            <select value={artifactVis} onChange={(e) => setArtifactVis(e.target.value)}>
              <option value="OPAQUE_EXECUTABLE">OPAQUE_EXECUTABLE (Black-Box Handle)</option>
              <option value="INSPECTABLE_LICENSED">INSPECTABLE_LICENSED (Police Enforced)</option>
              <option value="PUBLIC">PUBLIC</option>
            </select>
          </div>
          <textarea
            rows={5}
            className="mono"
            value={artifactBody}
            onChange={(e) => setArtifactBody(e.target.value)}
          />
          <button type="submit" className="primary">
            Store SHA-256 Blob &amp; Mint k CopySlots
          </button>
        </form>
      )}

      {/* TAB 5: Live Interactive Chrome Grid */}
      {tab === "chrome" && (
        <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
          <form
            className="card"
            onSubmit={handleOpenBrowser}
            style={{ display: "grid", gridTemplateColumns: "1fr 2fr auto", gap: 10, alignItems: "center" }}
          >
            <input
              placeholder="Citizen ID (optional)"
              value={browserCitizenId}
              onChange={(e) => setBrowserCitizenId(e.target.value)}
            />
            <input
              placeholder="Initial URL (e.g. https://zahl.ai)"
              value={browserUrl}
              onChange={(e) => setBrowserUrl(e.target.value)}
            />
            <button type="submit" className="primary">
              + Launch Backend Chrome Session
            </button>
          </form>

          {sessions.length === 0 ? (
            <div className="card" style={{ color: "var(--muted)", fontSize: 13 }}>
              No active backend Headless Chrome sessions. Click &ldquo;Launch Backend Chrome Session&rdquo;
              above to start streaming live CDP frames over WebSocket.
            </div>
          ) : (
            <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(460px, 1fr))", gap: 16 }}>
              {sessions.map((s) => (
                <ChromeLiveTile key={s.session_id} session={s} wsBase={wsBase} onRefresh={refreshAll} />
              ))}
            </div>
          )}
        </div>
      )}

      {/* TAB 6: Comms Network */}
      {tab === "comms" && (
        <form className="card" onSubmit={handleSendComms} style={{ maxWidth: 680, display: "flex", flexDirection: "column", gap: 10 }}>
          <h2 style={{ marginTop: 0, fontSize: 16 }}>Communication Network (100% Owner Auditable)</h2>
          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
            <input
              value={commsChannel}
              onChange={(e) => setCommsChannel(e.target.value)}
              placeholder="Channel (e.g. general)"
            />
            <input
              value={commsSender}
              onChange={(e) => setCommsSender(e.target.value)}
              placeholder="Sender ID"
            />
          </div>
          <textarea
            rows={3}
            required
            placeholder="Message body..."
            value={commsBody}
            onChange={(e) => setCommsBody(e.target.value)}
          />
          <button type="submit" className="primary">
            Broadcast to Channel
          </button>
        </form>
      )}
    </div>
  );
}

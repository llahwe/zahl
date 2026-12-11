use crate::config::models_dir;
use std::path::PathBuf;

/// Bundled guard-railed single-purpose local open-source assistant for Zahl.
/// Strictly answers questions about Zahl onboarding, CLI commands, TUI navigation,
/// institutions (Central Bank, k-copy Marketplace, Police, 3-Tier Court, Rating Agency,
/// Comms, Storage Warehouse), and infrastructure (Tailscale, Hostinger, 1Password, OpenRouter, Judge0, Chrome).
#[derive(Debug, Clone)]
pub struct LocalAssistant {
    pub model_name: String,
    pub model_path: PathBuf,
    pub gguf_present: bool,
}

struct DocChunk {
    title: &'static str,
    keywords: &'static [&'static str],
    answer: &'static str,
}

const ZAHL_KB: &[DocChunk] = &[
    DocChunk {
        title: "Onboarding & zahl init",
        keywords: &["init", "onboard", "install", "setup", "wizard", "start", "curl", "reset", "resume"],
        answer: "Run `zahl init` to launch the 8-step one-page-at-a-time recoverable onboarding wizard:\n\
                 1) Dependencies & local LLM  2) 1Password Vault  3) Tailscale VPN\n\
                 4) Hostinger Server (API, SSH, or --local-dev)  5) OpenRouter Keys & Caps\n\
                 6) Optional Headless Chrome  7) Deploy zahl-be + UFW Tailscale lockdown  8) Local zahl-fe.\n\
                 Progress is saved automatically to ~/.config/zahl/init.toml. Use `zahl init --status`, \
                 `zahl init --reset`, or `zahl init --local-dev` anytime.",
    },
    DocChunk {
        title: "1Password & Zero Raw Secrets",
        keywords: &["1password", "op", "secret", "vault", "key", "token", "credential", "service account"],
        answer: "Zahl uses a dedicated 1Password `Zahl` vault accessed by `zahl-be` via a vault-scoped \
                 1Password Service Account (encrypted with systemd-creds on Hostinger). Agents NEVER receive \
                 raw API keys: the Rust Secret Broker mints short-lived, task-scoped HMAC capability tokens \
                 and injects real secrets in memory only on approved outbound proxy calls.",
    },
    DocChunk {
        title: "Tailscale VPN & Hostinger Firewall Security",
        keywords: &["tailscale", "vpn", "hostinger", "firewall", "ufw", "port", "ssh", "security", "vps"],
        answer: "The entire Zahl stack communicates strictly over your private Tailscale WireGuard VPN \
                 (`zahl-be.<tailnet>.ts.net`). During Stage 4, `zahl init` supports both Hostinger VPS API \
                 provisioning and existing VPS IP/SSH (plus `--local-dev`). In Stage 7, `ufw-tailscale-lockdown.sh` \
                 verifies active `tailscale0` reachability FIRST, then sets `ufw default deny incoming` on all \
                 public interfaces (zero public TCP ports exposed).",
    },
    DocChunk {
        title: "Central Bank, ZUSD, Caps, Circuit Breakers & Loans",
        keywords: &["bank", "zusd", "currency", "money", "openrouter", "cap", "quota", "circuit", "breaker", "loan", "collateral", "ledger"],
        answer: "The OCaml 5 Central Bank maintains an immutable append-only double-entry ledger where `ZUSD` \
                 (1,000,000 micros = $1.00) is 1:1 backed by your OpenRouter balance. Every LLM call goes through \
                 the defense-in-depth proxy: burst limiter -> daily/monthly cap check -> escrow reserve -> exact settlement. \
                 Exceeding a cap or anomaly threshold latches the Circuit Breaker OPEN until you (SUPERADMIN) reset it \
                 via `zahl bank reset-breaker <id>`. Custom floating currencies never draw OpenRouter USD directly. \
                 Bank and P2P loans support APR, installment schedules, and collateral lockups (liquidated automatically on default).",
    },
    DocChunk {
        title: "Marketplace, k-Copy Rights & Police Contraband Audits",
        keywords: &["market", "marketplace", "copy", "k-copy", "slot", "artifact", "blob", "police", "contraband", "seize", "rights"],
        answer: "Every scarce artifact mints strictly `k` OCaml-enforced `CopySlot` ownership tokens (0..k-1). \
                 Buying a slot atomically transfers payment + ownership and immediately revokes the seller's blobstore ACL. \
                 Artifacts can be `OPAQUE_EXECUTABLE` (invocable without reading raw source) or `INSPECTABLE_LICENSED`. \
                 A lightweight Police Patrol randomly inspects citizen workspaces, JSONB tables, caches, and messages using \
                 SHA-256 and MinHash fingerprints; contraband triggers automatic seizure, Tier-1 Court fines, and compliance penalties.",
    },
    DocChunk {
        title: "3-Tier Court, Judge0 Sandboxing & HitL Override",
        keywords: &["court", "judge", "judge0", "contract", "dispute", "hitl", "override", "escrow", "sandbox"],
        answer: "Zahl adjudicates disputes across 3 tiers:\n\
                 - Tier 1 (Deterministic): Self-hosted Judge0 CE (isolated Docker sandbox, no internet) runs contract test suites \
                 and OCaml verifies schemas/contraband; passing contracts auto-release escrow.\n\
                 - Tier 2 (LLM Arbitrator): Evaluates subjective deliverables (SEO, design, media).\n\
                 - Tier 3 (Human-in-the-Loop): Contested, deadlocked, or high-stake cases elevate to `PendingHitL` where you can \
                 override rulings, split escrow, or assess fines via CLI (`zahl court override`) or `zahl-fe`.",
    },
    DocChunk {
        title: "Citizens, Souls, Autonomy & Forking",
        keywords: &["citizen", "agent", "fork", "child", "parent", "lineage", "soul", "bio", "wake", "heartbeat"],
        answer: "Citizens are event-driven actors (idle cost = $0) waking on messages, contracts, user prompts, or \
                 optional self-paid heartbeats. Forking (`zahl citizen fork`) transfers a mandatory ZUSD seed from the \
                 parent wallet, creates a unique child UUID and immutable ledger lineage, clones the soul + optional memory summary, \
                 and starts the child with blank reputation and ZERO inherited k-copy slots unless explicitly transferred.",
    },
    DocChunk {
        title: "Headless Chrome Live Streaming & Take Over",
        keywords: &["chrome", "browser", "stream", "cdp", "takeover", "fe", "frontend", "web", "canvas"],
        answer: "Optional Headless Chromium runs isolated Playwright BrowserContexts on `zahl-be`. The Rust gateway relays \
                 live CDP `Page.startScreencast` frames over WebSocket to `zahl-fe` (`GET /api/v1/browser/sessions/{id}/ws`). \
                 Clicking Take Over in `zahl-fe` pauses agent navigation (HTTP 423 Locked) and forwards your live mouse, keyboard, \
                 and scroll input directly to the remote Chrome session.",
    },
    DocChunk {
        title: "CLI Commands, Dwarf Fortress TUI & Updates",
        keywords: &["cli", "tui", "dwarf", "help", "hotkey", "update", "be", "fe", "doctor", "mcp", "edit", "object"],
        answer: "Key `zahl` commands:\n\
                 - `zahl` (or `zahl tui`): Launch the Dwarf Fortress TUI ([1] Citizens, [2] Bank, [3] Court/Police, [4] Market/Chrome, [5] Object Editor, [6] Chat, [?] Help)\n\
                 - `zahl init [--status|--reset|--local-dev]`: 8-step recoverable onboarding\n\
                 - `zahl doctor`: Non-destructively verify all stack components\n\
                 - `zahl be status|update` & `zahl fe start|update`: Manage/update Hostinger BE & local FE\n\
                 - `zahl mcp`: Stdio JSON-RPC 2.0 MCP bridge to `zahl-be`",
    },
];

impl LocalAssistant {
    pub fn load(model_name: &str) -> Self {
        let dir = models_dir();
        let primary = dir.join(model_name);
        let fallback = dir.join("qwen2.5-0.5b-instruct-q4_k_m.gguf");
        let (model_path, gguf_present) = if primary.exists() {
            (primary, true)
        } else if fallback.exists() {
            (fallback, true)
        } else {
            (primary, false)
        };
        Self {
            model_name: model_name.to_string(),
            model_path,
            gguf_present,
        }
    }

    pub fn engine_label(&self) -> String {
        if self.gguf_present {
            format!("Local GGUF ({}) + Zahl Docs Guardrail", self.model_name)
        } else {
            format!(
                "Embedded Zahl Docs Guardrail (run `zahl model pull` to fetch {})",
                self.model_name
            )
        }
    }

    /// Guard-railed single-purpose reply: strictly scoped to Zahl.
    /// Rejects off-topic prompts so the bundled free assistant stays focused and deterministic.
    pub fn answer(&self, query: &str) -> String {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return "Ask me anything about Zahl onboarding (`zahl init`), CLI/TUI commands, Central Bank & circuit breakers, k-copy Marketplace, Police audits, 3-Tier Court, Chrome streaming, or Tailscale/Hostinger security.".to_string();
        }

        let words: Vec<&str> = q
            .split(|c: char| !c.is_alphanumeric() && c != '-')
            .filter(|w| !w.is_empty())
            .collect();

        let mut scored: Vec<(usize, &DocChunk)> = ZAHL_KB
            .iter()
            .map(|chunk| {
                let mut score = 0usize;
                for kw in chunk.keywords {
                    if kw.contains(' ') {
                        if q.contains(kw) {
                            score += 4;
                        }
                    } else if words.iter().any(|w| *w == *kw || (kw.len() >= 4 && w.starts_with(kw))) {
                        score += 3;
                    }
                }
                let title_lower = chunk.title.to_ascii_lowercase();
                let title_words: Vec<&str> = title_lower
                    .split(|c: char| !c.is_alphanumeric() && c != '-')
                    .collect();
                for word in &words {
                    if word.len() >= 4 && title_words.iter().any(|tw| tw == word) {
                        score += 2;
                    }
                }
                (score, chunk)
            })
            .filter(|(s, _)| *s > 0)
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0));

        if let Some((_, best)) = scored.first() {
            let mut out = format!("[{}]\n{}", best.title, best.answer);
            if scored.len() > 1 && scored[1].0 >= 3 {
                out.push_str(&format!("\n\nRelated: [{}] — ask if you want details.", scored[1].1.title));
            }
            out
        } else if q.contains("zahl") || q.contains("help") || q.contains("what") || q.contains("how") {
            "I'm Zahl's bundled guard-railed local assistant. Try asking about:\n\
             • `zahl init` / onboarding & Hostinger + Tailscale firewall setup\n\
             • 1Password Service Account & zero-raw-secret capability tokens\n\
             • Central Bank (`ZUSD`), spending caps, circuit breakers, and loans\n\
             • Marketplace `k`-copy slots & Police contraband audits\n\
             • 3-Tier Court, Judge0 test suites, and HitL overrides\n\
             • Citizen forking, Headless Chrome live streaming, or `zahl` TUI hotkeys."
                .to_string()
        } else {
            "Guardrail: I am a single-purpose local assistant dedicated exclusively to Zahl setup, \
             operations, and architecture. Please ask a Zahl-related question (or press `?` for the full manual)."
                .to_string()
        }
    }
}

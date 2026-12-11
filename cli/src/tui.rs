use crate::client::ZahlClient;
use crate::config::ZahlConfig;
use crate::llm::LocalAssistant;
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Tabs, Wrap};
use ratatui::Terminal;
use serde_json::Value;
use std::io;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Society = 0,
    Bank = 1,
    CourtPolice = 2,
    MarketBrowser = 3,
    ObjectEditor = 4,
    AssistantChat = 5,
}

impl ActiveTab {
    fn titles() -> Vec<&'static str> {
        vec![
            "[1] Society",
            "[2] Bank",
            "[3] Court & Police",
            "[4] Market & Chrome",
            "[5] Object Editor",
            "[6] Assistant Chat",
        ]
    }
}

/// Validates a Zahl Object JSON draft before staging/committing to `zahl-be`.
pub fn validate_zahl_object_json(kind: &str, raw: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| format!("Invalid JSON syntax: {e}"))?;
    let obj = v.as_object().ok_or("Root must be a JSON object")?;
    match kind {
        "citizen" => {
            if obj.get("handle").and_then(|x| x.as_str()).unwrap_or("").trim().is_empty() {
                return Err("citizen.handle must be a non-empty string".into());
            }
            if obj.get("initial_zusd_micros").and_then(|x| x.as_i64()).unwrap_or(-1) < 0 {
                return Err("citizen.initial_zusd_micros must be a non-negative integer".into());
            }
        }
        "policy" => {
            if obj.get("target_id").and_then(|x| x.as_str()).unwrap_or("").trim().is_empty() {
                return Err("policy.target_id is required".into());
            }
            if obj.get("daily_cap_micros").and_then(|x| x.as_i64()).unwrap_or(-1) < 0 {
                return Err("policy.daily_cap_micros must be >= 0".into());
            }
        }
        _ => {}
    }
    Ok(v)
}

const HELP_PAGES: &[(&str, &str)] = &[
    (
        "Page 1/4 — Navigation & Global Hotkeys",
        "  [1] Society Map & Citizens (lineage, souls, status)\n\
         \x20 [2] Central Bank & Immutable Double-Entry Ledger\n\
         \x20 [3] 3-Tier Court Docket & Police Contraband Audits\n\
         \x20 [4] Marketplace, k-Copy Vault & Backend Chrome Sessions\n\
         \x20 [5] Versioned Type-Validated Object/Element Editor\n\
         \x20 [6] Guard-Railed Local Open-Source LLM Assistant Chat\n\
         \x20 [r] Refresh live telemetry from zahl-be over Tailscale\n\
         \x20 [p] Trigger live Police Contraband Patrol sweep\n\
         \x20 [?] / [F1] Toggle this Paginated Help Manual (←/→ flip pages)\n\
         \x20 [q] Quit TUI",
    ),
    (
        "Page 2/4 — Economic & Legal Institutions",
        "  • Central Bank: Append-only double-entry ledger in PostgreSQL + OCaml 5.\n\
         \x20   ZUSD (1,000,000 micros = $1.00) is backed 1:1 by OpenRouter balance.\n\
         \x20   Custom internal currencies float freely on the Marketplace.\n\
         \x20 • Circuit Breakers: Exceeding daily/monthly caps or burst thresholds\n\
         \x20   instantly halts OpenRouter calls until SUPERADMIN resets it.\n\
         \x20 • Marketplace & k-Copy Rights: OCaml enforces <= k CopySlot tokens.\n\
         \x20   Purchase atomically transfers rights and revokes seller blob ACL.\n\
         \x20 • Police Inspector: Randomly scans citizen storage & messages for\n\
         \x20   contraband hashes/fingerprints -> automatic seizure + fine.",
    ),
    (
        "Page 3/4 — 3-Tier Court, Judge0 & Citizen Forking",
        "  • Tier 1: Self-hosted Judge0 CE (isolated sandbox, zero network) runs\n\
         \x20   contract test suites; passing suites auto-release escrow.\n\
         \x20 • Tier 2: Court Arbitrator LLM handles subjective rubrics.\n\
         \x20 • Tier 3 (HitL): Contested or high-stake cases elevate to PendingHitL;\n\
         \x20   you have dictatorial override power via CLI or zahl-fe.\n\
         \x20 • Forking: Parent funds mandatory ZUSD seed -> child gets unique UUID,\n\
         \x20   immutable ledger lineage, cloned soul, blank reputation, 0 CopySlots.",
    ),
    (
        "Page 4/4 — Security, Tailscale & CLI Operations",
        "  • Zero public ports: zahl-be binds strictly to Tailscale (tailscale0)\n\
         \x20   behind ufw-tailscale-lockdown.sh.\n\
         \x20 • Zero raw secrets: 1Password vault-scoped Service Account + ephemeral\n\
         \x20   HMAC task-scoped capability tokens.\n\
         \x20 • Useful CLI commands:\n\
         \x20   zahl init [--status|--reset|--local-dev]\n\
         \x20   zahl doctor  |  zahl be update  |  zahl fe start  |  zahl mcp",
    ),
];

struct TuiSnapshot {
    connected: bool,
    core_version: String,
    citizens: Vec<Value>,
    ledger: Vec<Value>,
    court_cases: Vec<Value>,
    browser_sessions: Vec<Value>,
    status_line: String,
}

impl Default for TuiSnapshot {
    fn default() -> Self {
        Self {
            connected: false,
            core_version: "offline".into(),
            citizens: vec![],
            ledger: vec![],
            court_cases: vec![],
            browser_sessions: vec![],
            status_line: "Press [r] to sync with zahl-be over Tailscale".into(),
        }
    }
}

async fn fetch_snapshot(client: &ZahlClient) -> TuiSnapshot {
    let mut snap = TuiSnapshot::default();
    match client.health().await {
        Ok(h) if h["ok"] == true => {
            snap.connected = true;
            snap.core_version = h["core_version"]
                .as_str()
                .unwrap_or("ocaml5")
                .to_string();
            snap.citizens = client.list_citizens().await.unwrap_or_default();
            snap.ledger = client.list_ledger(25).await.unwrap_or_default();
            snap.court_cases = client.list_court_cases(false).await.unwrap_or_default();
            snap.browser_sessions = client.list_browser_sessions().await.unwrap_or_default();
            snap.status_line = format!(
                "Synced with {} ({} citizens, {} txs, {} cases)",
                client.base_url(),
                snap.citizens.len(),
                snap.ledger.len(),
                snap.court_cases.len()
            );
        }
        Ok(h) => {
            snap.status_line = format!("Backend error: {}", h["error"]);
        }
        Err(e) => {
            snap.status_line = format!(
                "Offline ({}) — local LLM [6] & Editor [5] still work! ({e})",
                client.base_url()
            );
        }
    }
    snap
}

pub async fn run_tui(cfg: &ZahlConfig) -> Result<()> {
    let client = ZahlClient::new(&cfg.backend_url, &cfg.bearer_token);
    let assistant = LocalAssistant::load(&cfg.local_llm_model);
    let mut snap = fetch_snapshot(&client).await;

    let mut active_tab = ActiveTab::Society;
    let mut help_open = false;
    let mut help_page = 0usize;

    // Chat state for Tab 6
    let mut chat_input = String::new();
    let mut chat_history: Vec<(String, String)> = vec![(
        "ASSISTANT".into(),
        format!("Ready ({}). Ask any Zahl question!", assistant.engine_label()),
    )];

    // Object Editor state for Tab 5
    let editor_draft = serde_json::to_string_pretty(&serde_json::json!({
        "handle": "harvester-01",
        "display_name": "Harvester Alpha",
        "group_id": "research",
        "system_prompt": "Construct verified web & code harnesses.",
        "initial_zusd_micros": 5000000
    }))?;
    let mut editor_validation = "Draft v1 — Press [v] to type-validate, [c] to commit to zahl-be".to_string();

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = (|| -> Result<()> {
        let rt_handle = tokio::runtime::Handle::current();
        loop {
            terminal.draw(|f| {
                let area = f.area();
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(3),
                        Constraint::Length(3),
                        Constraint::Min(10),
                        Constraint::Length(2),
                    ])
                    .split(area);

                // Top Dwarf Fortress Telemetry Deck
                let conn_span = if snap.connected {
                    Span::styled(" ● ONLINE ", Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD))
                } else {
                    Span::styled(" ○ OFFLINE ", Style::default().fg(Color::Black).bg(Color::Red).add_modifier(Modifier::BOLD))
                };
                let header = Paragraph::new(Line::from(vec![
                    Span::styled(" ◈ ZAHL ", Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)),
                    Span::raw(" "),
                    conn_span,
                    Span::raw(format!(
                        "  Core: {}  |  Citizens: {}  |  Ledger: {}  |  Court: {}  |  Chrome: {}  |  [?] Help",
                        snap.core_version,
                        snap.citizens.len(),
                        snap.ledger.len(),
                        snap.court_cases.len(),
                        snap.browser_sessions.len(),
                    )),
                ]))
                .block(Block::default().borders(Borders::ALL).border_type(BorderType::Double));
                f.render_widget(header, chunks[0]);

                // Tabs
                let tabs = Tabs::new(ActiveTab::titles())
                    .select(active_tab as usize)
                    .highlight_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
                    .block(Block::default().borders(Borders::BOTTOM));
                f.render_widget(tabs, chunks[1]);

                // Main Content Panel
                match active_tab {
                    ActiveTab::Society => {
                        let items: Vec<ListItem> = if snap.citizens.is_empty() {
                            vec![ListItem::new("  No citizens yet. Press [5] Object Editor -> [c] to provision one, or run `zahl citizen create`.")]
                        } else {
                            snap.citizens
                                .iter()
                                .map(|c| {
                                    let parent = c["parent_citizen_id"].as_str().unwrap_or("");
                                    let lineage = if parent.is_empty() {
                                        "GENESIS".to_string()
                                    } else {
                                        format!("FORK OF {parent}")
                                    };
                                    ListItem::new(format!(
                                        "  @{} ({})  [{}]  group={}  id={}",
                                        c["handle"].as_str().unwrap_or("?"),
                                        c["display_name"].as_str().unwrap_or(""),
                                        lineage,
                                        c["group_id"].as_str().unwrap_or("default"),
                                        c["citizen_id"].as_str().unwrap_or(""),
                                    ))
                                })
                                .collect()
                        };
                        let list = List::new(items).block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_type(BorderType::Double)
                                .title(" Citizens & Lineage Registry "),
                        );
                        f.render_widget(list, chunks[2]);
                    }
                    ActiveTab::Bank => {
                        let items: Vec<ListItem> = if snap.ledger.is_empty() {
                            vec![ListItem::new("  No ledger transactions fetched yet. Press [r] to refresh.")]
                        } else {
                            snap.ledger
                                .iter()
                                .map(|tx| {
                                    ListItem::new(format!(
                                        "  {}  [{:<16}]  {}",
                                        tx["tx_id"].as_str().unwrap_or(""),
                                        tx["kind"].as_str().unwrap_or(""),
                                        tx["memo"].as_str().unwrap_or(""),
                                    ))
                                })
                                .collect()
                        };
                        let list = List::new(items).block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_type(BorderType::Double)
                                .title(" Central Bank — Immutable Append-Only Double-Entry Ledger "),
                        );
                        f.render_widget(list, chunks[2]);
                    }
                    ActiveTab::CourtPolice => {
                        let items: Vec<ListItem> = if snap.court_cases.is_empty() {
                            vec![ListItem::new("  Court docket is clear. Press [p] to run a live Police Contraband Patrol sweep.")]
                        } else {
                            snap.court_cases
                                .iter()
                                .map(|c| {
                                    ListItem::new(format!(
                                        "  {}  [{}]  {} vs {}  tier={} status={} — {}",
                                        c["case_id"].as_str().unwrap_or(""),
                                        c["kind"].as_str().unwrap_or(""),
                                        c["plaintiff_id"].as_str().unwrap_or(""),
                                        c["defendant_id"].as_str().unwrap_or(""),
                                        c["tier"],
                                        c["status"],
                                        c["evidence_summary"].as_str().unwrap_or(""),
                                    ))
                                })
                                .collect()
                        };
                        let list = List::new(items).block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_type(BorderType::Double)
                                .title(" 3-Tier Court Docket & Police Contraband Enforcement — [p] Run Patrol "),
                        );
                        f.render_widget(list, chunks[2]);
                    }
                    ActiveTab::MarketBrowser => {
                        let mut lines = vec![
                            Line::from(Span::styled(
                                "  Active Backend Headless Chrome Sessions (streamed live to zahl-fe):",
                                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                            )),
                        ];
                        if snap.browser_sessions.is_empty() {
                            lines.push(Line::from("    (no active headless Chrome sessions)"));
                        } else {
                            for b in &snap.browser_sessions {
                                lines.push(Line::from(format!(
                                    "    • {}  citizen={}  url={}  takeover={}",
                                    b["session_id"].as_str().unwrap_or(""),
                                    b["citizen_id"].as_str().unwrap_or(""),
                                    b["current_url"].as_str().unwrap_or(""),
                                    b["human_takeover"],
                                )));
                            }
                        }
                        lines.push(Line::from(""));
                        lines.push(Line::from(Span::styled(
                            "  Marketplace & k-Copy Vault: Use `zahl-fe` or MCP tools to mint, list, and trade k-copy CopySlots.",
                            Style::default().fg(Color::Yellow),
                        )));
                        let p = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_type(BorderType::Double)
                                .title(" Marketplace, k-Copy Rights & Live Chrome Sessions "),
                        );
                        f.render_widget(p, chunks[2]);
                    }
                    ActiveTab::ObjectEditor => {
                        let ed_chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Min(8), Constraint::Length(3)])
                            .split(chunks[2]);
                        let draft_p = Paragraph::new(editor_draft.as_str()).block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_type(BorderType::Double)
                                .title(" Versioned Safe Object Editor (Citizen Draft JSON) — [v] Validate  [c] Commit "),
                        );
                        f.render_widget(draft_p, ed_chunks[0]);
                        let val_p = Paragraph::new(editor_validation.as_str())
                            .style(Style::default().fg(Color::Cyan))
                            .block(Block::default().borders(Borders::ALL).title(" Type Validation Status "));
                        f.render_widget(val_p, ed_chunks[1]);
                    }
                    ActiveTab::AssistantChat => {
                        let chat_chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Min(6), Constraint::Length(3)])
                            .split(chunks[2]);
                        let mut lines = Vec::new();
                        for (role, text) in &chat_history {
                            let color = if role == "YOU" { Color::Yellow } else { Color::Cyan };
                            lines.push(Line::from(Span::styled(
                                format!("[{role}]"),
                                Style::default().fg(color).add_modifier(Modifier::BOLD),
                            )));
                            for l in text.lines() {
                                lines.push(Line::from(format!("  {l}")));
                            }
                            lines.push(Line::from(""));
                        }
                        let hist = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_type(BorderType::Double)
                                .title(format!(" Guard-Railed Local LLM Assistant — {} ", assistant.engine_label())),
                        );
                        f.render_widget(hist, chat_chunks[0]);
                        let inp = Paragraph::new(format!("> {chat_input}_"))
                            .block(Block::default().borders(Borders::ALL).title(" Ask Zahl Assistant [Enter] "));
                        f.render_widget(inp, chat_chunks[1]);
                    }
                }

                // Bottom Status Bar
                let status = Paragraph::new(format!("  {}  |  [1-6] Views  [r] Sync  [?] Help  [q] Quit", snap.status_line))
                    .style(Style::default().fg(Color::DarkGray));
                f.render_widget(status, chunks[3]);

                // Paginated Help Modal
                if help_open {
                    let popup = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Percentage(15), Constraint::Percentage(70), Constraint::Percentage(15)])
                        .split(area)[1];
                    let popup = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Percentage(10), Constraint::Percentage(80), Constraint::Percentage(10)])
                        .split(popup)[1];
                    f.render_widget(Clear, popup);
                    let (title, body) = HELP_PAGES[help_page];
                    let help_p = Paragraph::new(body).wrap(Wrap { trim: false }).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_type(BorderType::Double)
                            .title(format!(" {title} — [←/→] Pages  [Esc] Close "))
                            .style(Style::default().fg(Color::Yellow)),
                    );
                    f.render_widget(help_p, popup);
                }
            })?;

            if event::poll(Duration::from_millis(100))? {
                if let Event::Key(key) = event::read()? {
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }
                    if help_open {
                        match key.code {
                            KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') => help_open = false,
                            KeyCode::Right => help_page = (help_page + 1) % HELP_PAGES.len(),
                            KeyCode::Left => {
                                help_page = (help_page + HELP_PAGES.len() - 1) % HELP_PAGES.len()
                            }
                            _ => {}
                        }
                        continue;
                    }

                    if active_tab == ActiveTab::AssistantChat {
                        match key.code {
                            KeyCode::Esc => active_tab = ActiveTab::Society,
                            KeyCode::Enter => {
                                let q = chat_input.trim().to_string();
                                if !q.is_empty() {
                                    let reply = assistant.answer(&q);
                                    chat_history.push(("YOU".into(), q));
                                    chat_history.push(("ASSISTANT".into(), reply));
                                    chat_input.clear();
                                }
                            }
                            KeyCode::Backspace => {
                                chat_input.pop();
                            }
                            KeyCode::Char(c) => chat_input.push(c),
                            _ => {}
                        }
                        continue;
                    }

                    match key.code {
                        KeyCode::Char('q') => break,
                        KeyCode::Char('?') | KeyCode::F(1) => help_open = true,
                        KeyCode::Char('1') => active_tab = ActiveTab::Society,
                        KeyCode::Char('2') => active_tab = ActiveTab::Bank,
                        KeyCode::Char('3') => active_tab = ActiveTab::CourtPolice,
                        KeyCode::Char('4') => active_tab = ActiveTab::MarketBrowser,
                        KeyCode::Char('5') => active_tab = ActiveTab::ObjectEditor,
                        KeyCode::Char('6') => active_tab = ActiveTab::AssistantChat,
                        KeyCode::Char('r') => {
                            snap = rt_handle.block_on(fetch_snapshot(&client));
                        }
                        KeyCode::Char('p') => {
                            let _ = rt_handle.block_on(client.run_police_patrol());
                            snap = rt_handle.block_on(fetch_snapshot(&client));
                            snap.status_line = "Police Patrol sweep completed!".into();
                        }
                        KeyCode::Char('v') if active_tab == ActiveTab::ObjectEditor => {
                            match validate_zahl_object_json("citizen", &editor_draft) {
                                Ok(_) => {
                                    editor_validation =
                                        "VALID: Citizen JSON passed strict schema check. Press [c] to commit!".into();
                                }
                                Err(e) => {
                                    editor_validation = format!("VALIDATION ERROR: {e}");
                                }
                            }
                        }
                        KeyCode::Char('c') if active_tab == ActiveTab::ObjectEditor => {
                            match validate_zahl_object_json("citizen", &editor_draft) {
                                Ok(v) => {
                                    let res = rt_handle.block_on(client.create_citizen(
                                        v["handle"].as_str().unwrap_or("agent"),
                                        v["display_name"].as_str().unwrap_or("Agent"),
                                        v["group_id"].as_str().unwrap_or("default"),
                                        v["system_prompt"].as_str().unwrap_or(""),
                                        v["initial_zusd_micros"].as_i64().unwrap_or(0),
                                    ));
                                    match res {
                                        Ok(out) if out["ok"] == true => {
                                            editor_validation = format!(
                                                "COMMITTED! New citizen_id = {}",
                                                out["citizen_id"].as_str().unwrap_or("")
                                            );
                                            snap = rt_handle.block_on(fetch_snapshot(&client));
                                        }
                                        Ok(out) => {
                                            editor_validation =
                                                format!("COMMIT REJECTED: {}", out["error"]);
                                        }
                                        Err(e) => {
                                            editor_validation = format!("COMMIT ERROR: {e}");
                                        }
                                    }
                                }
                                Err(e) => editor_validation = format!("VALIDATION ERROR: {e}"),
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    })();

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    res
}

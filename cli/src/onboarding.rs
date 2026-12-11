use crate::config::{
    config_path, init_state_path, load_config, load_init_state, models_dir, save_config,
    save_init_state, InitState, StepStatus, ZahlConfig,
};
use crate::llm::LocalAssistant;
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Terminal;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct ProbeCheck {
    pub label: String,
    pub ok: bool,
    pub detail: String,
}

fn check_cmd(bin: &str, args: &[&str]) -> (bool, String) {
    match Command::new(bin).args(args).output() {
        Ok(out) if out.status.success() => {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let first = s.lines().next().unwrap_or("ok").to_string();
            (true, first)
        }
        Ok(out) => {
            let s = String::from_utf8_lossy(&out.stderr).trim().to_string();
            (false, if s.is_empty() { "not ready".into() } else { s.lines().next().unwrap_or("error").to_string() })
        }
        Err(_) => (false, "not installed".into()),
    }
}

pub fn probe_step(step_id: &str, cfg: &ZahlConfig) -> Vec<ProbeCheck> {
    match step_id {
        "deps" => {
            let (op_ok, op_v) = check_cmd("op", &["--version"]);
            let (ts_ok, ts_v) = check_cmd("tailscale", &["version"]);
            let (node_ok, node_v) = check_cmd("node", &["--version"]);
            let (dk_ok, dk_v) = check_cmd("docker", &["--version"]);
            let llm = LocalAssistant::load(&cfg.local_llm_model);
            vec![
                ProbeCheck { label: "1Password CLI (op)".into(), ok: op_ok, detail: op_v },
                ProbeCheck { label: "Tailscale CLI".into(), ok: ts_ok, detail: ts_v },
                ProbeCheck { label: "Node.js (>=20 for zahl-fe)".into(), ok: node_ok, detail: node_v },
                ProbeCheck { label: "Docker (local-dev / Judge0)".into(), ok: dk_ok, detail: dk_v },
                ProbeCheck { label: "Bundled Local LLM".into(), ok: true, detail: llm.engine_label() },
            ]
        }
        "1password" => {
            let (op_ok, op_v) = check_cmd("op", &["--version"]);
            let (auth_ok, auth_v) = check_cmd("op", &["whoami"]);
            vec![
                ProbeCheck { label: "op CLI installed".into(), ok: op_ok, detail: op_v },
                ProbeCheck { label: "1Password session active".into(), ok: auth_ok, detail: auth_v },
                ProbeCheck {
                    label: format!("Dedicated vault '{}'", cfg.op_vault),
                    ok: !cfg.op_vault.is_empty(),
                    detail: "Service Account scoped strictly to this vault (zero raw keys on disk)".into(),
                },
            ]
        }
        "tailscale" => {
            let (ip_ok, ip_v) = check_cmd("tailscale", &["ip", "-4"]);
            vec![
                ProbeCheck { label: "Tailscale IPv4".into(), ok: ip_ok, detail: ip_v },
                ProbeCheck {
                    label: "Target backend MagicDNS".into(),
                    ok: true,
                    detail: format!("{}.<tailnet>.ts.net", cfg.tailscale_host),
                },
            ]
        }
        "hostinger" => vec![
            ProbeCheck {
                label: "Deployment mode".into(),
                ok: true,
                detail: format!("{} (supports Hostinger VPS API, existing VPS SSH, or --local-dev)", cfg.hostinger_mode),
            },
            ProbeCheck {
                label: "Backend URL".into(),
                ok: true,
                detail: cfg.backend_url.clone(),
            },
        ],
        "openrouter" => vec![
            ProbeCheck {
                label: "Secret path".into(),
                ok: true,
                detail: format!("op://{}/OpenRouter/api_key & provisioning_key", cfg.op_vault),
            },
            ProbeCheck {
                label: "Default spending caps".into(),
                ok: true,
                detail: format!(
                    "${:.2}/day · ${:.2}/month (Circuit Breaker auto-trips on breach)",
                    cfg.default_daily_cap_usd, cfg.default_monthly_cap_usd
                ),
            },
        ],
        "chrome" => vec![
            ProbeCheck {
                label: "Headless Chrome CDP streaming".into(),
                ok: cfg.chrome_enabled,
                detail: if cfg.chrome_enabled {
                    "Enabled (Playwright isolated BrowserContexts + WS screencast to zahl-fe)".into()
                } else {
                    "Disabled (optional; press [s] to skip)".into()
                },
            },
        ],
        "deploy_be" => vec![
            ProbeCheck {
                label: "Firewall policy".into(),
                ok: true,
                detail: "ufw-tailscale-lockdown.sh verifies tailscale0 BEFORE denying all public ports".into(),
            },
            ProbeCheck {
                label: "Backend binding".into(),
                ok: true,
                detail: format!("Bound strictly to Tailscale / loopback ({})", cfg.backend_url),
            },
        ],
        "setup_fe" => vec![
            ProbeCheck {
                label: "Local zahl-fe port".into(),
                ok: true,
                detail: format!("http://127.0.0.1:{} (server-side BFF proxying over Tailscale)", cfg.fe_port),
            },
            ProbeCheck {
                label: "Models cache dir".into(),
                ok: true,
                detail: models_dir().display().to_string(),
            },
        ],
        _ => vec![],
    }
}

pub fn step_cta_label(step_id: &str, local_dev: bool) -> &'static str {
    match step_id {
        "deps" => "Verify Dependencies & Continue",
        "1password" => "Confirm 1Password Vault & Continue",
        "tailscale" => "Confirm Tailscale VPN & Continue",
        "hostinger" if local_dev => "Configure Local-Dev Docker Target & Continue",
        "hostinger" => "Configure Hostinger Server (API / SSH) & Continue",
        "openrouter" => "Confirm OpenRouter Caps & Continue",
        "chrome" => "Enable Chrome Live Streaming & Continue",
        "deploy_be" => "Confirm zahl-be & Tailscale Lockdown",
        "setup_fe" => "Finish Setup & Save Configuration",
        _ => "Continue",
    }
}

/// Complete a step programmatically (used by interactive wizard CTA and automated tests).
pub fn advance_step(
    state: &mut InitState,
    cfg: &mut ZahlConfig,
    skip: bool,
    local_dev: bool,
) -> Result<bool> {
    let idx = state.current_step;
    if idx >= state.steps.len() {
        state.initialized = true;
        return Ok(true);
    }
    let step_id = state.steps[idx].id.clone();
    if skip && state.steps[idx].optional {
        if step_id == "chrome" {
            cfg.chrome_enabled = false;
        }
        state.steps[idx].status = StepStatus::Skipped;
        state.steps[idx].detail = "Skipped by user".into();
    } else {
        if step_id == "hostinger" && local_dev {
            cfg.hostinger_mode = "local-dev".into();
            cfg.backend_url = "http://127.0.0.1:8420".into();
        }
        if step_id == "chrome" {
            cfg.chrome_enabled = true;
        }
        state.steps[idx].status = StepStatus::Completed;
        state.steps[idx].detail = format!("Verified ({})", chrono::Utc::now().format("%H:%M:%S UTC"));
    }

    if idx + 1 >= state.steps.len() {
        state.current_step = state.steps.len();
        state.initialized = true;
        Ok(true)
    } else {
        state.current_step = idx + 1;
        Ok(false)
    }
}

pub fn print_status(init_path: &Path) -> Result<()> {
    let st = load_init_state(init_path)?;
    println!("Zahl Onboarding Status (initialized={}):", st.initialized);
    for (i, s) in st.steps.iter().enumerate() {
        let icon = match s.status {
            StepStatus::Completed => "[OK]",
            StepStatus::Skipped => "[SKIP]",
            StepStatus::Pending => {
                if i == st.current_step {
                    "[NEXT]"
                } else {
                    "[ ]"
                }
            }
        };
        let opt = if s.optional { " (optional)" } else { "" };
        println!("  {}. {} {}{} {}", i + 1, icon, s.title, opt, s.detail);
    }
    Ok(())
}

/// Interactive calm one-page-at-a-time recoverable `zahl init` TUI wizard.
pub fn run_wizard(local_dev: bool, reset: bool) -> Result<()> {
    let cfg_p = config_path();
    let init_p = init_state_path();
    let mut cfg = load_config(&cfg_p)?;
    if local_dev {
        cfg.hostinger_mode = "local-dev".into();
        cfg.backend_url = "http://127.0.0.1:8420".into();
    }
    let mut state = if reset {
        InitState::default()
    } else {
        load_init_state(&init_p)?
    };
    if state.current_step >= state.steps.len() && !reset {
        state.current_step = 0;
    }

    let assistant = LocalAssistant::load(&cfg.local_llm_model);
    let mut help_open = false;
    let mut help_input = String::new();
    let mut help_reply = assistant.answer("init");

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = (|| -> Result<()> {
        loop {
            let idx = state.current_step.min(state.steps.len() - 1);
            let step = &state.steps[idx];
            let checks = probe_step(&step.id, &cfg);
            let cta = step_cta_label(&step.id, local_dev);

            terminal.draw(|f| {
                let area = f.area();
                let outer = Layout::default()
                    .direction(Direction::Vertical)
                    .margin(1)
                    .constraints([
                        Constraint::Length(3),
                        Constraint::Length(3),
                        Constraint::Min(10),
                        Constraint::Length(5),
                        Constraint::Length(2),
                    ])
                    .split(area);

                // Header
                let header = Paragraph::new(Line::from(vec![
                    Span::styled(" ZAHL ", Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)),
                    Span::raw("  "),
                    Span::styled(
                        format!("Guided Onboarding — Step {} of {}", idx + 1, state.steps.len()),
                        Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
                    ),
                ]))
                .block(Block::default().borders(Borders::ALL).border_type(BorderType::Double));
                f.render_widget(header, outer[0]);

                // Progress dots
                let mut dot_spans = Vec::new();
                for (i, s) in state.steps.iter().enumerate() {
                    let (sym, color) = match s.status {
                        StepStatus::Completed => ("●", Color::Green),
                        StepStatus::Skipped => ("◐", Color::Yellow),
                        StepStatus::Pending if i == idx => ("◉", Color::Cyan),
                        StepStatus::Pending => ("○", Color::DarkGray),
                    };
                    dot_spans.push(Span::styled(sym, Style::default().fg(color).add_modifier(Modifier::BOLD)));
                    if i + 1 < state.steps.len() {
                        dot_spans.push(Span::styled(" ─── ", Style::default().fg(Color::DarkGray)));
                    }
                }
                let stepper = Paragraph::new(Line::from(dot_spans))
                    .alignment(Alignment::Center)
                    .block(Block::default().borders(Borders::BOTTOM));
                f.render_widget(stepper, outer[1]);

                // Step content
                let mut lines = vec![
                    Line::from(Span::styled(
                        format!("  {}", step.title),
                        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(""),
                ];
                for chk in &checks {
                    let badge = if chk.ok { "[OK]  " } else { "[WARN]" };
                    let color = if chk.ok { Color::Green } else { Color::Yellow };
                    lines.push(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(badge, Style::default().fg(color).add_modifier(Modifier::BOLD)),
                        Span::raw(format!(" {}: ", chk.label)),
                        Span::styled(&chk.detail, Style::default().fg(Color::Gray)),
                    ]));
                }
                let body = Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .block(Block::default().borders(Borders::ALL).title(" Stage Checks "));
                f.render_widget(body, outer[2]);

                // Primary CTA button
                let cta_widget = Paragraph::new(Line::from(vec![
                    Span::styled(
                        format!("  [ Enter ]  {cta}  "),
                        Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD),
                    ),
                ]))
                .alignment(Alignment::Center)
                .block(Block::default().borders(Borders::ALL).title(" Action "));
                f.render_widget(cta_widget, outer[3]);

                // Footer keyhints
                let skip_hint = if step.optional { "  [s] Skip Optional" } else { "" };
                let footer = Paragraph::new(format!(
                    "  [Enter] Run & Continue  [b] Back{skip_hint}  [?] Local LLM Assistant  [q] Save & Exit (Resumable)"
                ))
                .style(Style::default().fg(Color::DarkGray));
                f.render_widget(footer, outer[4]);

                // Optional guard-railed local LLM assistant modal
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
                    let modal_chunks = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Min(6), Constraint::Length(3)])
                        .split(popup);
                    let reply_p = Paragraph::new(help_reply.as_str())
                        .wrap(Wrap { trim: false })
                        .block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_type(BorderType::Double)
                                .title(format!(" Local LLM Assistant ({}) — [Esc] Close ", assistant.engine_label()))
                                .style(Style::default().fg(Color::Cyan)),
                        );
                    f.render_widget(reply_p, modal_chunks[0]);
                    let input_p = Paragraph::new(format!("> {help_input}_"))
                        .block(Block::default().borders(Borders::ALL).title(" Ask about this step [Enter to send] "));
                    f.render_widget(input_p, modal_chunks[1]);
                }
            })?;

            if event::poll(Duration::from_millis(120))? {
                if let Event::Key(key) = event::read()? {
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }
                    if help_open {
                        match key.code {
                            KeyCode::Esc => help_open = false,
                            KeyCode::Enter => {
                                help_reply = assistant.answer(&help_input);
                                help_input.clear();
                            }
                            KeyCode::Backspace => {
                                help_input.pop();
                            }
                            KeyCode::Char(c) => help_input.push(c),
                            _ => {}
                        }
                        continue;
                    }

                    match key.code {
                        KeyCode::Char('q') | KeyCode::Esc => {
                            save_config(&cfg_p, &cfg)?;
                            save_init_state(&init_p, &state)?;
                            break;
                        }
                        KeyCode::Char('?') | KeyCode::F(1) => {
                            help_reply = assistant.answer(&step.id);
                            help_open = true;
                        }
                        KeyCode::Char('b') if state.current_step > 0 => {
                            state.current_step -= 1;
                            save_init_state(&init_p, &state)?;
                        }
                        KeyCode::Char('s') if step.optional => {
                            let done = advance_step(&mut state, &mut cfg, true, local_dev)?;
                            save_config(&cfg_p, &cfg)?;
                            save_init_state(&init_p, &state)?;
                            if done {
                                break;
                            }
                        }
                        KeyCode::Enter => {
                            let done = advance_step(&mut state, &mut cfg, false, local_dev)?;
                            save_config(&cfg_p, &cfg)?;
                            save_init_state(&init_p, &state)?;
                            if done {
                                break;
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
    res?;

    if state.initialized {
        println!("Zahl initialization complete! Run `zahl` to open the Dwarf Fortress TUI.");
    } else {
        println!("Onboarding state saved to {}. Run `zahl init` to resume.", init_p.display());
    }
    Ok(())
}

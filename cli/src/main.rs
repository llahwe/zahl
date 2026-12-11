use anyhow::Result;
use clap::{Parser, Subcommand};
use std::io::{self, BufRead, Write};
use zahl_cli::client::ZahlClient;
use zahl_cli::config::{config_path, init_state_path, load_config};
use zahl_cli::llm::LocalAssistant;
use zahl_cli::onboarding::{print_status, run_wizard};
use zahl_cli::remote::{manage_frontend, run_doctor, update_backend};
use zahl_cli::tui::run_tui;

#[derive(Parser)]
#[command(
    name = "zahl",
    version,
    about = "Zahl — Personalized Recursive Agent Society CLI & Dwarf Fortress TUI"
)]
struct Cli {
    /// Override backend URL (defaults to ~/.config/zahl/config.toml)
    #[arg(long, global = true)]
    backend: Option<String>,

    /// Override Bearer token
    #[arg(long, global = true)]
    token: Option<String>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Launch the Dwarf Fortress-inspired TUI (default when running `zahl`)
    Tui,
    /// Guided 8-step one-page-at-a-time recoverable onboarding wizard
    Init {
        #[arg(long)]
        status: bool,
        #[arg(long)]
        reset: bool,
        #[arg(long)]
        local_dev: bool,
    },
    /// Non-destructively verify all 8 onboarding stages, Tailscale, 1Password, and zahl-be
    Doctor,
    /// Ask the bundled guard-railed local open-source LLM assistant (zero cloud cost)
    Ask {
        question: Vec<String>,
    },
    /// Citizen lifecycle commands
    Citizen {
        #[command(subcommand)]
        action: CitizenCmd,
    },
    /// Central Bank & Ledger commands
    Bank {
        #[command(subcommand)]
        action: BankCmd,
    },
    /// 3-Tier Court & HitL commands
    Court {
        #[command(subcommand)]
        action: CourtCmd,
    },
    /// Lightweight Police contraband enforcement
    Police {
        #[command(subcommand)]
        action: PoliceCmd,
    },
    /// Manage & update the Hostinger Backend (zahl-be) over Tailscale
    Be {
        #[command(subcommand)]
        action: BeCmd,
    },
    /// Manage & update the local Next.js Frontend (zahl-fe)
    Fe {
        #[command(subcommand)]
        action: FeCmd,
    },
    /// Stdio JSON-RPC 2.0 MCP server bridge forwarding to zahl-be's POST /mcp
    Mcp,
}

#[derive(Subcommand)]
enum CitizenCmd {
    List,
    Create {
        handle: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long, default_value = "default")]
        group: String,
        #[arg(long, default_value = "")]
        prompt: String,
        #[arg(long, default_value_t = 1_000_000)]
        zusd_micros: i64,
    },
    Fork {
        parent_id: String,
        child_handle: String,
        #[arg(long, default_value = "Spawned child agent")]
        context: String,
        #[arg(long, default_value_t = 500_000)]
        seed_micros: i64,
    },
}

#[derive(Subcommand)]
enum BankCmd {
    Balance {
        account_id: String,
        #[arg(long, default_value = "ZUSD")]
        currency: String,
    },
    Ledger {
        #[arg(long, default_value_t = 25)]
        limit: i32,
    },
}

#[derive(Subcommand)]
enum CourtCmd {
    List {
        #[arg(long)]
        pending_hitl: bool,
    },
    Override {
        case_id: String,
        /// APPROVE_FULL | APPROVE_PARTIAL | REFUND_ESCROW | FINE_AND_SEIZE | DISMISS
        ruling: String,
        #[arg(long, default_value_t = 0)]
        amount_micros: i64,
        #[arg(long, default_value = "Superadmin HitL ruling")]
        rationale: String,
    },
}

#[derive(Subcommand)]
enum PoliceCmd {
    Patrol,
}

#[derive(Subcommand)]
enum BeCmd {
    Status,
    Update {
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum FeCmd {
    Start {
        #[arg(long)]
        dry_run: bool,
    },
    Update {
        #[arg(long)]
        dry_run: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let mut cfg = load_config(&config_path())?;
    if let Some(b) = cli.backend {
        cfg.backend_url = b;
    }
    if let Some(t) = cli.token {
        cfg.bearer_token = t;
    }
    let client = ZahlClient::new(&cfg.backend_url, &cfg.bearer_token);

    match cli.command.unwrap_or(Commands::Tui) {
        Commands::Tui => run_tui(&cfg).await?,
        Commands::Init {
            status,
            reset,
            local_dev,
        } => {
            if status {
                print_status(&init_state_path())?;
            } else {
                run_wizard(local_dev, reset)?;
            }
        }
        Commands::Doctor => run_doctor(&cfg).await?,
        Commands::Ask { question } => {
            let assistant = LocalAssistant::load(&cfg.local_llm_model);
            let q = question.join(" ");
            println!("{}", assistant.answer(&q));
        }
        Commands::Citizen { action } => match action {
            CitizenCmd::List => {
                let list = client.list_citizens().await?;
                println!("{}", serde_json::to_string_pretty(&list)?);
            }
            CitizenCmd::Create {
                handle,
                name,
                group,
                prompt,
                zusd_micros,
            } => {
                let out = client
                    .create_citizen(&handle, &name, &group, &prompt, zusd_micros)
                    .await?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
            CitizenCmd::Fork {
                parent_id,
                child_handle,
                context,
                seed_micros,
            } => {
                let out = client
                    .fork_citizen(&parent_id, &child_handle, &context, seed_micros)
                    .await?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
        },
        Commands::Bank { action } => match action {
            BankCmd::Balance {
                account_id,
                currency,
            } => {
                let out = client.get_balance(&account_id, &currency).await?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
            BankCmd::Ledger { limit } => {
                let out = client.list_ledger(limit).await?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
        },
        Commands::Court { action } => match action {
            CourtCmd::List { pending_hitl } => {
                let out = client.list_court_cases(pending_hitl).await?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
            CourtCmd::Override {
                case_id,
                ruling,
                amount_micros,
                rationale,
            } => {
                let out = client
                    .hitl_override(&case_id, &ruling, amount_micros, &rationale)
                    .await?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
        },
        Commands::Police { action } => match action {
            PoliceCmd::Patrol => {
                let out = client.run_police_patrol().await?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
        },
        Commands::Be { action } => match action {
            BeCmd::Status => {
                let h = client.health().await?;
                println!("{}", serde_json::to_string_pretty(&h)?);
            }
            BeCmd::Update { dry_run } => update_backend(&cfg, dry_run)?,
        },
        Commands::Fe { action } => match action {
            FeCmd::Start { dry_run } => manage_frontend(&cfg, "start", dry_run)?,
            FeCmd::Update { dry_run } => manage_frontend(&cfg, "update", dry_run)?,
        },
        Commands::Mcp => {
            let stdin = io::stdin();
            let mut stdout = io::stdout();
            for line in stdin.lock().lines() {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                let req: serde_json::Value = serde_json::from_str(&line)?;
                let resp = client.mcp_forward(req).await?;
                writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
                stdout.flush()?;
            }
        }
    }
    Ok(())
}

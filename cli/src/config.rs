use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ZahlConfig {
    pub backend_url: String,
    pub tailscale_host: String,
    pub hostinger_mode: String, // "api" | "ssh" | "local-dev"
    pub hostinger_vps_ip: String,
    pub op_vault: String,
    pub bearer_token: String,
    pub chrome_enabled: bool,
    pub fe_port: u16,
    pub local_llm_model: String,
    pub default_daily_cap_usd: f64,
    pub default_monthly_cap_usd: f64,
}

impl Default for ZahlConfig {
    fn default() -> Self {
        Self {
            backend_url: "http://127.0.0.1:8420".to_string(),
            tailscale_host: "zahl-be".to_string(),
            hostinger_mode: "local-dev".to_string(),
            hostinger_vps_ip: String::new(),
            op_vault: "Zahl".to_string(),
            bearer_token: String::new(),
            chrome_enabled: true,
            fe_port: 3000,
            local_llm_model: "qwen2.5-1.5b-instruct-q4_k_m.gguf".to_string(),
            default_daily_cap_usd: 5.0,
            default_monthly_cap_usd: 50.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    Completed,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitState {
    pub initialized: bool,
    pub current_step: usize,
    pub steps: Vec<StepRecord>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepRecord {
    pub id: String,
    pub title: String,
    pub optional: bool,
    pub status: StepStatus,
    pub detail: String,
}

impl Default for InitState {
    fn default() -> Self {
        Self {
            initialized: false,
            current_step: 0,
            steps: vec![
                StepRecord {
                    id: "deps".into(),
                    title: "System Dependencies & Local LLM".into(),
                    optional: false,
                    status: StepStatus::Pending,
                    detail: String::new(),
                },
                StepRecord {
                    id: "1password".into(),
                    title: "1Password Vault & Service Account".into(),
                    optional: false,
                    status: StepStatus::Pending,
                    detail: String::new(),
                },
                StepRecord {
                    id: "tailscale".into(),
                    title: "Tailscale Private VPN".into(),
                    optional: false,
                    status: StepStatus::Pending,
                    detail: String::new(),
                },
                StepRecord {
                    id: "hostinger".into(),
                    title: "Hostinger Backend Server".into(),
                    optional: false,
                    status: StepStatus::Pending,
                    detail: String::new(),
                },
                StepRecord {
                    id: "openrouter".into(),
                    title: "OpenRouter Keys & Spending Guardrails".into(),
                    optional: false,
                    status: StepStatus::Pending,
                    detail: String::new(),
                },
                StepRecord {
                    id: "chrome".into(),
                    title: "Headless Chrome Live Streaming [Optional]".into(),
                    optional: true,
                    status: StepStatus::Pending,
                    detail: String::new(),
                },
                StepRecord {
                    id: "deploy_be".into(),
                    title: "Deploy zahl-be & Lock Down UFW Firewall".into(),
                    optional: false,
                    status: StepStatus::Pending,
                    detail: String::new(),
                },
                StepRecord {
                    id: "setup_fe".into(),
                    title: "Configure Local zahl-fe & End-to-End Smoke Test".into(),
                    optional: false,
                    status: StepStatus::Pending,
                    detail: String::new(),
                },
            ],
            updated_at_ms: chrono::Utc::now().timestamp_millis(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ZAHL_CONFIG_DIR") {
        return PathBuf::from(custom);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".config").join("zahl")
}

pub fn models_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("zahl")
        .join("models")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn init_state_path() -> PathBuf {
    config_dir().join("init.toml")
}

pub fn load_config(path: &Path) -> Result<ZahlConfig> {
    if !path.exists() {
        return Ok(ZahlConfig::default());
    }
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("Failed reading {}", path.display()))?;
    match toml::from_str::<ZahlConfig>(&raw) {
        Ok(cfg) => Ok(cfg),
        Err(_) => {
            // Gracefully preserve incompatible legacy configs (e.g. from earlier projects)
            let backup = path.with_extension("toml.legacy.bak");
            let _ = std::fs::rename(path, &backup);
            let fresh = ZahlConfig::default();
            let _ = save_config(path, &fresh);
            eprintln!(
                "[zahl] Backed up incompatible legacy config to {} and initialized fresh defaults.",
                backup.display()
            );
            Ok(fresh)
        }
    }
}

pub fn save_config(path: &Path, cfg: &ZahlConfig) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let raw = toml::to_string_pretty(cfg)?;
    std::fs::write(path, raw)?;
    Ok(())
}

pub fn load_init_state(path: &Path) -> Result<InitState> {
    if !path.exists() {
        return Ok(InitState::default());
    }
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("Failed reading {}", path.display()))?;
    Ok(toml::from_str(&raw)?)
}

pub fn save_init_state(path: &Path, st: &InitState) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut copy = st.clone();
    copy.updated_at_ms = chrono::Utc::now().timestamp_millis();
    let raw = toml::to_string_pretty(&copy)?;
    std::fs::write(path, raw)?;
    Ok(())
}

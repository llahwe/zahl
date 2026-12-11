use crate::client::ZahlClient;
use crate::config::{init_state_path, load_init_state, ZahlConfig};
use crate::onboarding::probe_step;
use anyhow::{anyhow, Result};
use std::process::Command;

/// Non-destructive health verification across all 8 onboarding layers + live `zahl-be`.
pub async fn run_doctor(cfg: &ZahlConfig) -> Result<()> {
    println!("=== Zahl Doctor ===");
    let init = load_init_state(&init_state_path())?;
    println!("Onboarding initialized: {}", init.initialized);
    for stage in ["deps", "1password", "tailscale", "hostinger", "openrouter", "chrome", "deploy_be", "setup_fe"] {
        println!("\n[Stage: {stage}]");
        for chk in probe_step(stage, cfg) {
            let icon = if chk.ok { "OK" } else { "WARN" };
            println!("  [{icon:<4}] {}: {}", chk.label, chk.detail);
        }
    }
    println!("\n[Live Backend Check: {}]", cfg.backend_url);
    let client = ZahlClient::new(&cfg.backend_url, &cfg.bearer_token);
    match client.health().await {
        Ok(v) if v["ok"] == true => {
            println!(
                "  [OK  ] zahl-be reachable — core={}, citizens={}, ledger_txs={}",
                v["core_version"], v["citizen_count"], v["ledger_tx_count"]
            );
        }
        Ok(v) => println!("  [WARN] zahl-be returned error: {}", v),
        Err(e) => println!("  [WARN] zahl-be unreachable: {e}"),
    }
    Ok(())
}

/// Update `zahl-be` on the Hostinger server over Tailscale SSH (zero public ports required).
pub fn update_backend(cfg: &ZahlConfig, dry_run: bool) -> Result<()> {
    if cfg.hostinger_mode == "local-dev" {
        println!("Mode is local-dev: rebuilding local OCaml core & Rust gateway...");
        if dry_run {
            println!("[dry-run] Would run: bash scripts/gen-proto.sh && dune build && cargo build --release");
            return Ok(());
        }
        let status = Command::new("bash")
            .args(["-c", "eval \"$(opam env)\" && (cd core && dune build) && cargo build --release -p zahl-be-gateway"])
            .status()?;
        if !status.success() {
            return Err(anyhow!("Local backend rebuild failed"));
        }
        println!("Local zahl-be rebuilt successfully.");
        return Ok(());
    }

    let remote_host = format!("root@{}", cfg.tailscale_host);
    let remote_cmd = "cd /opt/zahl && git pull --ff-only && bash scripts/gen-proto.sh && eval \"$(opam env)\" && (cd core && dune build) && cargo build --release -p zahl-be-gateway && systemctl restart zahl-be-core zahl-be-gateway";
    if dry_run {
        println!("[dry-run] ssh {remote_host} '{remote_cmd}'");
        return Ok(());
    }
    println!("Updating zahl-be on {remote_host} over Tailscale VPN...");
    let status = Command::new("ssh")
        .args(["-o", "BatchMode=yes", &remote_host, remote_cmd])
        .status()?;
    if !status.success() {
        return Err(anyhow!("Remote Hostinger update failed over Tailscale SSH"));
    }
    println!("Hostinger zahl-be updated and restarted cleanly.");
    Ok(())
}

/// Start or update the local Next.js `zahl-fe` studio proxying over Tailscale to `zahl-be`.
pub fn manage_frontend(cfg: &ZahlConfig, action: &str, dry_run: bool) -> Result<()> {
    let web_dir = std::env::current_dir()?.join("web");
    if dry_run {
        println!(
            "[dry-run] zahl-fe {action} in {} (ZAHL_BACKEND_URL={}, PORT={})",
            web_dir.display(),
            cfg.backend_url,
            cfg.fe_port
        );
        return Ok(());
    }
    if !web_dir.exists() {
        return Err(anyhow!(
            "Frontend directory {} not found (run from Zahl repo root or install zahl-fe)",
            web_dir.display()
        ));
    }
    match action {
        "update" => {
            let st = Command::new("npm")
                .args(["install"])
                .current_dir(&web_dir)
                .status()?;
            if !st.success() {
                return Err(anyhow!("npm install failed in web/"));
            }
            let st2 = Command::new("npm")
                .args(["run", "build"])
                .current_dir(&web_dir)
                .status()?;
            if !st2.success() {
                return Err(anyhow!("npm run build failed in web/"));
            }
            println!("Local zahl-fe updated & built cleanly.");
        }
        "start" => {
            println!(
                "Starting local zahl-fe on http://127.0.0.1:{} -> proxying to {}",
                cfg.fe_port, cfg.backend_url
            );
            let st = Command::new("npm")
                .args(["run", "start", "--", "-p", &cfg.fe_port.to_string(), "-H", "127.0.0.1"])
                .env("ZAHL_BACKEND_URL", &cfg.backend_url)
                .env("ZAHL_BEARER_TOKEN", &cfg.bearer_token)
                .current_dir(&web_dir)
                .status()?;
            if !st.success() {
                return Err(anyhow!("zahl-fe exited with error"));
            }
        }
        other => return Err(anyhow!("Unknown fe action: {other}")),
    }
    Ok(())
}

use uuid::Uuid;
use zahl_cli::config::{
    load_config, load_init_state, save_config, save_init_state, InitState, StepStatus, ZahlConfig,
};
use zahl_cli::llm::LocalAssistant;
use zahl_cli::onboarding::advance_step;
use zahl_cli::tui::validate_zahl_object_json;

#[test]
fn local_assistant_answers_zahl_topics_and_enforces_guardrail() {
    let assistant = LocalAssistant::load("qwen2.5-1.5b-instruct-q4_k_m.gguf");

    let r_bank = assistant.answer("How do circuit breakers and OpenRouter caps work?");
    assert!(r_bank.contains("Central Bank"));
    assert!(r_bank.contains("ZUSD"));

    let r_police = assistant.answer("How does the Police inspect k-copy contraband?");
    assert!(r_police.contains("Police"));
    assert!(r_police.contains("CopySlot"));

    let r_ts = assistant.answer("How does Tailscale secure Hostinger ports?");
    assert!(r_ts.contains("Tailscale"));
    assert!(r_ts.contains("ufw-tailscale-lockdown"));

    // Off-topic prompt must be refused by single-purpose guardrail
    let r_off = assistant.answer("Give me a chocolate lasagna recipe for dinner");
    assert!(r_off.starts_with("Guardrail:"));
}

#[test]
fn onboarding_8_step_recoverable_state_machine() {
    let dir = std::env::temp_dir().join(format!("zahl-init-test-{}", Uuid::new_v4()));
    let cfg_p = dir.join("config.toml");
    let init_p = dir.join("init.toml");

    let mut cfg = ZahlConfig::default();
    let mut state = InitState::default();
    assert_eq!(state.steps.len(), 8);
    assert!(!state.initialized);

    // Complete first 5 required steps (deps, 1password, tailscale, hostinger, openrouter)
    for _ in 0..5 {
        let done = advance_step(&mut state, &mut cfg, false, true).unwrap();
        assert!(!done);
    }
    assert_eq!(state.current_step, 5);
    assert_eq!(cfg.hostinger_mode, "local-dev");

    // Persist mid-onboarding and reload (verifies recoverable state!)
    save_config(&cfg_p, &cfg).unwrap();
    save_init_state(&init_p, &state).unwrap();

    let mut resumed_cfg = load_config(&cfg_p).unwrap();
    let mut resumed_state = load_init_state(&init_p).unwrap();
    assert_eq!(resumed_state.current_step, 5);
    assert_eq!(resumed_state.steps[5].id, "chrome");
    assert!(resumed_state.steps[5].optional);

    // Skip optional Chrome step
    let done = advance_step(&mut resumed_state, &mut resumed_cfg, true, true).unwrap();
    assert!(!done);
    assert_eq!(resumed_state.steps[5].status, StepStatus::Skipped);
    assert!(!resumed_cfg.chrome_enabled);

    // Complete final 2 steps (deploy_be, setup_fe)
    assert!(!advance_step(&mut resumed_state, &mut resumed_cfg, false, true).unwrap());
    assert!(advance_step(&mut resumed_state, &mut resumed_cfg, false, true).unwrap());
    assert!(resumed_state.initialized);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn object_editor_type_validation() {
    let good = r#"{"handle":"architect","initial_zusd_micros":500000}"#;
    assert!(validate_zahl_object_json("citizen", good).is_ok());

    let bad_empty_handle = r#"{"handle":"   ","initial_zusd_micros":500000}"#;
    assert!(validate_zahl_object_json("citizen", bad_empty_handle).is_err());

    let bad_neg = r#"{"handle":"architect","initial_zusd_micros":-10}"#;
    assert!(validate_zahl_object_json("citizen", bad_neg).is_err());

    let bad_pol = r#"{"target_id":"cit-1","daily_cap_micros":-1}"#;
    assert!(validate_zahl_object_json("policy", bad_pol).is_err());
}

#[test]
fn load_config_handles_partial_and_legacy_files_gracefully() {
    let dir = std::env::temp_dir().join(format!("zahl-cfg-legacy-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_p = dir.join("config.toml");

    // Partial/legacy config missing `backend_url` should fall back cleanly to defaults
    std::fs::write(&cfg_p, "# Legacy Bloomberg config\nsec_user_agent = \"test@example.com\"\n").unwrap();
    let loaded = load_config(&cfg_p).unwrap();
    assert_eq!(loaded.backend_url, "http://127.0.0.1:8420");
    assert_eq!(loaded.op_vault, "Zahl");

    let _ = std::fs::remove_dir_all(&dir);
}

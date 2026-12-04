//! Antigravity (`agy`) provider management: direct switching writes only the
//! Enterprise Gateway keys of `~/.gemini/config/config.json`.
use serde_json::{json, Value};

use cc_switch_lib::{
    AppType, McpService, MultiAppConfig, PromptService, Provider, ProviderService, SkillService,
};

#[path = "support.rs"]
mod support;
use support::{ensure_test_home, lock_test_mutex, reset_test_fs, state_from_config};

fn config_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join(".gemini").join("config").join("config.json")
}

fn read(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read config.json"))
        .expect("parse config.json")
}

fn relay() -> Provider {
    Provider::with_id(
        "relay".to_string(),
        "Relay".to_string(),
        json!({
            "env": {"GEMINI_API_KEY": "sk-relay", "GOOGLE_GEMINI_BASE_URL": "https://relay.test/v1"},
            "config": {},
            "gateway": {
                "models": ["gemini-4-neon-low", "gemini-4-neon-high"],
                "defaultModel": "gemini-4-neon-high",
                "caCertPath": "/tmp/relay-ca.pem"
            }
        }),
        None,
    )
}

fn login() -> Provider {
    let mut provider = Provider::with_id(
        "google".to_string(),
        "Google Official".to_string(),
        json!({"env": {}, "config": {}}),
        None,
    );
    provider.category = Some("official".to_string());
    provider
}

fn seeded_config(current: &str) -> MultiAppConfig {
    let mut config = MultiAppConfig::default();
    let manager = config.get_manager_mut(&AppType::Agy).expect("agy manager");
    manager.current = current.to_string();
    for provider in [relay(), login()] {
        manager.providers.insert(provider.id.clone(), provider);
    }
    config
}

#[test]
fn switch_writes_gateway_and_preserves_user_keys() {
    let _guard = lock_test_mutex();
    reset_test_fs();
    let home = ensure_test_home();
    let path = config_path(home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "plugins": {"swarm": {"enabled": true}},
            "userSettings": {"themeMode": "dark"}
        }))
        .unwrap(),
    )
    .unwrap();

    let state = state_from_config(seeded_config("google"));
    ProviderService::switch(&state, AppType::Agy, "relay").expect("switch to relay");

    let doc = read(&path);
    assert_eq!(doc["plugins"]["swarm"]["enabled"], true);
    assert_eq!(doc["userSettings"]["themeMode"], "dark");
    assert_eq!(
        doc["gateway"],
        json!({
            "enabled": true,
            "url": "https://relay.test",
            "apiKey": "sk-relay",
            "wireProtocol": "genai",
            "customHeaders": {"x-goog-api-key": "sk-relay"}
        })
    );
    assert_eq!(doc["models"]["defaultModelId"], "gemini-4-neon-high");
    assert_eq!(
        doc["models"]["list"],
        json!([{"modelId": "gemini-4-neon-low"}, {"modelId": "gemini-4-neon-high"}])
    );
    assert_eq!(doc["caCertPath"], "/tmp/relay-ca.pem");
    assert_eq!(
        cc_switch_lib::AppSettings::load()
            .current_provider_agy
            .as_deref(),
        Some("relay")
    );
    assert_eq!(
        state.db.get_current_provider("agy").unwrap().as_deref(),
        Some("relay")
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode & 0o077, 0, "config.json holds an API key: {mode:o}");
    }

    ProviderService::switch(&state, AppType::Agy, "google").expect("switch back to login");
    let doc = read(&path);
    assert!(doc.get("gateway").is_none(), "{doc}");
    assert!(doc.get("models").is_none(), "{doc}");
    assert!(doc.get("caCertPath").is_none(), "{doc}");
    assert_eq!(doc["plugins"]["swarm"]["enabled"], true);
    assert_eq!(doc["userSettings"]["themeMode"], "dark");
}

#[test]
fn switch_without_antigravity_installed_creates_no_files() {
    let _guard = lock_test_mutex();
    reset_test_fs();
    let home = ensure_test_home();

    let state = state_from_config(seeded_config("google"));
    ProviderService::switch(&state, AppType::Agy, "relay").expect("switch succeeds");

    assert!(!home.join(".gemini").exists());
    assert_eq!(
        state.db.get_current_provider("agy").unwrap().as_deref(),
        Some("relay")
    );
}

#[test]
fn import_reads_live_gateway_as_default_provider() {
    let _guard = lock_test_mutex();
    reset_test_fs();
    let home = ensure_test_home();
    let path = config_path(home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        serde_json::to_string(&json!({
            "gateway": {
                "enabled": true, "url": "https://www.micuapi.ai", "apiKey": "sk-live",
                "wireProtocol": "genai"
            },
            "models": {"defaultModelId": "gemini-4-neon",
                       "list": [{"modelId": "gemini-4-neon-low"}]}
        }))
        .unwrap(),
    )
    .unwrap();

    let state = state_from_config(MultiAppConfig::default());
    assert!(ProviderService::import_default_config(&state, AppType::Agy).expect("import"));
    let provider = state
        .db
        .get_provider_by_id("default", "agy")
        .unwrap()
        .expect("default provider");
    assert_eq!(provider.category.as_deref(), Some("custom"));
    assert_eq!(provider.settings_config["env"]["GEMINI_API_KEY"], "sk-live");
    assert_eq!(
        provider.settings_config["env"]["GOOGLE_GEMINI_BASE_URL"],
        "https://www.micuapi.ai"
    );
    assert_eq!(
        provider.settings_config["gateway"]["models"],
        json!(["gemini-4-neon-low"])
    );
    // Live file is untouched by an import.
    assert_eq!(read(&path)["gateway"]["apiKey"], "sk-live");
}

#[test]
fn import_without_gateway_creates_login_card_and_skips_when_uninstalled() {
    let _guard = lock_test_mutex();
    reset_test_fs();
    let home = ensure_test_home();

    let state = state_from_config(MultiAppConfig::default());
    assert!(ProviderService::import_default_config(&state, AppType::Agy).is_err());
    assert!(state.db.get_all_providers("agy").unwrap().is_empty());

    std::fs::create_dir_all(home.join(".gemini").join("antigravity-cli")).unwrap();
    assert!(ProviderService::import_default_config(&state, AppType::Agy).expect("import"));
    let provider = state
        .db
        .get_provider_by_id("default", "agy")
        .unwrap()
        .expect("login card");
    assert_eq!(provider.category.as_deref(), Some("official"));
    assert!(!config_path(home).exists());
}

#[test]
fn add_rejects_url_without_key() {
    let _guard = lock_test_mutex();
    reset_test_fs();
    let _home = ensure_test_home();

    let state = state_from_config(MultiAppConfig::default());
    let provider = Provider::with_id(
        "bad".to_string(),
        "Bad".to_string(),
        json!({"env": {"GOOGLE_GEMINI_BASE_URL": "https://relay.test"}}),
        None,
    );
    assert!(ProviderService::add(&state, AppType::Agy, provider).is_err());
}

#[test]
fn unsupported_features_reject_agy_without_touching_files() {
    let _guard = lock_test_mutex();
    reset_test_fs();
    let home = ensure_test_home();
    let config_dir = home.join(".gemini").join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let state = state_from_config(seeded_config("google"));

    let err = ProviderService::set_common_config_snippet(
        &state,
        AppType::Agy,
        Some("{\"a\":1}".to_string()),
    )
    .expect_err("common snippet rejected");
    assert!(err.to_string().contains("Antigravity"), "{err}");
    assert!(McpService::toggle_app(&state, "any", AppType::Agy, true).is_err());
    assert!(PromptService::create_prompt(&state, AppType::Agy, "p", "body").is_err());
    assert!(state.db.get_prompts("agy").unwrap().is_empty());
    assert!(SkillService::toggle_app("any", &AppType::Agy, true).is_err());
    assert!(SkillService::sync_all_enabled(Some(&AppType::Agy)).is_err());
    assert!(SkillService::get_app_skills_dir(&AppType::Agy).is_err());

    assert!(!config_dir.join("AGENTS.md").exists());
    assert!(!config_dir.join("skills").exists());
}

#[test]
fn malformed_current_agy_row_does_not_abort_sync() {
    let _guard = lock_test_mutex();
    reset_test_fs();
    let home = ensure_test_home();
    let path = config_path(home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{\"plugins\":{}}").unwrap();

    let mut config = seeded_config("broken");
    // A synced row with a URL but no key fails Antigravity validation.
    let broken = Provider::with_id(
        "broken".to_string(),
        "Broken".to_string(),
        json!({"env": {"GOOGLE_GEMINI_BASE_URL": "https://relay.test"}, "config": {}}),
        None,
    );
    config
        .get_manager_mut(&AppType::Agy)
        .unwrap()
        .providers
        .insert(broken.id.clone(), broken);
    let state = state_from_config(config);

    ProviderService::sync_current_to_live(&state).expect("other apps still sync");
    assert_eq!(read(&path), json!({"plugins": {}}));
}

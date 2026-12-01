use super::*;
use crate::*;
use std::fs;
use tempfile::TempDir;
use toly_core::{AccountConfig, ProviderKind};

#[test]
fn claude_and_codex_use_native_env_vars() {
    let profiles_root = TempDir::new().expect("temp dir");
    let registry = AdapterRegistry;

    let claude = AccountConfig::new(
        "claude-pro".parse().expect("id"),
        ProviderKind::Claude,
        "Claude Pro".parse().expect("label"),
    );
    let claude_env = registry
        .adapter_for(ProviderKind::Claude)
        .build_environment(&claude, profiles_root.path());
    assert_eq!(claude_env.env_vars[0].0, CLAUDE_CONFIG_DIR_ENV);

    let codex = AccountConfig::new(
        "codex-work".parse().expect("id"),
        ProviderKind::Codex,
        "Codex Work".parse().expect("label"),
    );
    let codex_env = registry
        .adapter_for(ProviderKind::Codex)
        .build_environment(&codex, profiles_root.path());
    assert_eq!(codex_env.env_vars[0].0, CODEX_HOME_ENV);
}

#[test]
fn copilot_uses_native_env_and_opencode_isolates_home_and_xdg() {
    let profiles_root = TempDir::new().expect("temp dir");
    let registry = AdapterRegistry;

    let copilot = AccountConfig::new(
        "copilot-work".parse().expect("id"),
        ProviderKind::Copilot,
        "Copilot Work".parse().expect("label"),
    );
    let copilot_adapter = registry.adapter_for(ProviderKind::Copilot);
    let copilot_env = copilot_adapter.build_environment(&copilot, profiles_root.path());
    let copilot_keys: Vec<&str> = copilot_env
        .env_vars
        .iter()
        .map(|(key, _)| key.as_str())
        .collect();
    assert_eq!(copilot_keys, vec![COPILOT_HOME_ENV]);
    assert_eq!(copilot_adapter.login_args(), vec!["login"]);

    let opencode = AccountConfig::new(
        "opencode-main".parse().expect("id"),
        ProviderKind::Opencode,
        "OpenCode".parse().expect("label"),
    );
    let opencode_adapter = registry.adapter_for(ProviderKind::Opencode);
    let opencode_env = opencode_adapter.build_environment(&opencode, profiles_root.path());
    let env_keys: Vec<&str> = opencode_env
        .env_vars
        .iter()
        .map(|(key, _)| key.as_str())
        .collect();
    assert_eq!(
        env_keys,
        vec![
            ENV_HOME,
            ENV_XDG_CONFIG_HOME,
            ENV_XDG_DATA_HOME,
            ENV_XDG_STATE_HOME,
            ENV_XDG_CACHE_HOME
        ]
    );
    assert_eq!(opencode_adapter.login_args(), vec!["auth", "login"]);
}

#[test]
fn clear_auth_removes_credentials_and_preserves_settings() {
    let profiles_root = TempDir::new().expect("profiles root");
    let registry = AdapterRegistry;

    for (provider, auth_rel) in [
        (ProviderKind::Agy, ".local/share/keyrings/login.keyring"),
        (ProviderKind::Claude, ".credentials.json"),
        (ProviderKind::Codex, "auth.json"),
        (ProviderKind::Copilot, "hosts.json"),
        (ProviderKind::Opencode, ".local/share/opencode/auth.json"),
    ] {
        let account = AccountConfig::new(
            format!("{provider}-test").parse().expect("id"),
            provider,
            "Test".parse().expect("label"),
        );
        let adapter = registry.adapter_for(provider);
        let env = adapter.build_environment(&account, profiles_root.path());
        assert!(!env.env_remove.is_empty(), "{provider} must strip host env");

        let auth_path = env.state_root().join(auth_rel);
        fs::create_dir_all(auth_path.parent().expect("parent")).expect("mkdir");
        assert!(!adapter.holds_login(&env).expect("inspect"), "{provider}");
        fs::write(&auth_path, "secret").expect("write auth");
        assert!(adapter.holds_login(&env).expect("inspect"), "{provider}");

        adapter.clear_auth(&env).expect("clear auth");
        assert!(!auth_path.exists(), "{provider} auth should be removed");
        assert!(!adapter.holds_login(&env).expect("inspect"), "{provider}");
    }
}

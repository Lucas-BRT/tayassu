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

#[test]
#[allow(clippy::too_many_lines)]
fn prepare_merges_tool_approvals_and_trust_without_leaking_auth() {
    let real_home = TempDir::new().expect("real home");
    let profiles_root = TempDir::new().expect("profiles root");
    let registry = AdapterRegistry;

    // Agy host settings: permissions + trustedWorkspaces + MCPs
    let agy_cli_dir = real_home.path().join(".gemini/antigravity-cli");
    fs::create_dir_all(&agy_cli_dir).expect("agy dir");
    fs::write(
        agy_cli_dir.join("settings.json"),
        r#"{"permissions":{"allow":["git","gh"]},"toolPermission":"auto","trustedWorkspaces":["/repo"],"allowNonWorkspaceAccess":true,"mcpServers":{"gortex":{}},"secretToken":"keep-out"}"#,
    )
    .expect("write agy settings");
    fs::write(
        real_home.path().join(".gemini/settings.json"),
        r#"{"hooks":{"preToolUse":[]},"mcpServers":{"m1":{}},"permissions":{"defaultMode":"acceptEdits"}}"#,
    )
    .expect("write gemini settings");

    let agy_account = AccountConfig::new(
        "agy-test".parse().expect("id"),
        ProviderKind::Agy,
        "Agy".parse().expect("label"),
    );
    let agy_env = registry
        .adapter_for(ProviderKind::Agy)
        .build_environment(&agy_account, profiles_root.path());
    agy_env.prepare(real_home.path()).expect("prepare agy");
    let agy_profile_settings = fs::read_to_string(
        agy_env
            .state_root()
            .join(".gemini/antigravity-cli/settings.json"),
    )
    .expect("read agy profile settings");
    assert!(agy_profile_settings.contains("\"permissions\""));
    assert!(agy_profile_settings.contains("\"toolPermission\""));
    assert!(agy_profile_settings.contains("\"trustedWorkspaces\""));
    assert!(agy_profile_settings.contains("\"allowNonWorkspaceAccess\""));
    assert!(!agy_profile_settings.contains("secretToken"));

    // Claude host settings: projects trust/allowedTools + autoMode, never oauthAccount/userID
    let claude_dir = real_home.path().join(".claude");
    fs::create_dir_all(&claude_dir).expect("claude dir");
    fs::write(
        real_home.path().join(".claude.json"),
        r#"{"mcpServers":{"gortex":{}},"projects":{"/repo":{"allowedTools":["Bash(git:*)"],"hasTrustDialogAccepted":true}},"hasCompletedOnboarding":true,"oauthAccount":{"email":"a@b.c"},"userID":"u1"}"#,
    )
    .expect("write .claude.json");
    fs::write(
        claude_dir.join("settings.json"),
        r#"{"permissions":{"allow":["Bash(gh:*)"]},"autoMode":{"enabled":true},"extraKnownMarketplaces":{"m":{}}}"#,
    )
    .expect("write claude settings");

    let claude_account = AccountConfig::new(
        "claude-test".parse().expect("id"),
        ProviderKind::Claude,
        "Claude".parse().expect("label"),
    );
    let claude_env = registry
        .adapter_for(ProviderKind::Claude)
        .build_environment(&claude_account, profiles_root.path());
    claude_env
        .prepare(real_home.path())
        .expect("prepare claude");
    let claude_profile_json = fs::read_to_string(claude_env.state_root().join(".claude.json"))
        .expect("read .claude.json");
    assert!(claude_profile_json.contains("\"projects\""));
    assert!(claude_profile_json.contains("hasTrustDialogAccepted"));
    assert!(claude_profile_json.contains("hasCompletedOnboarding"));
    assert!(!claude_profile_json.contains("oauthAccount"));
    assert!(!claude_profile_json.contains("userID"));
    let claude_profile_settings = fs::read_to_string(claude_env.state_root().join("settings.json"))
        .expect("read settings.json");
    assert!(claude_profile_settings.contains("\"autoMode\""));
    assert!(claude_profile_settings.contains("\"extraKnownMarketplaces\""));

    // Opencode host settings: permission + mcp, never auth
    let opencode_dir = real_home.path().join(".config/opencode");
    fs::create_dir_all(&opencode_dir).expect("opencode dir");
    fs::write(
        opencode_dir.join("opencode.json"),
        r#"{"mcp":{"gortex":{}},"permission":{"bash":"allow"},"apiKey":"secret"}"#,
    )
    .expect("write opencode.json");

    let opencode_account = AccountConfig::new(
        "opencode-test".parse().expect("id"),
        ProviderKind::Opencode,
        "Opencode".parse().expect("label"),
    );
    let opencode_env = registry
        .adapter_for(ProviderKind::Opencode)
        .build_environment(&opencode_account, profiles_root.path());
    opencode_env
        .prepare(real_home.path())
        .expect("prepare opencode");
    let opencode_profile_json = fs::read_to_string(
        opencode_env
            .state_root()
            .join(".config/opencode/opencode.json"),
    )
    .expect("read opencode.json");
    assert!(opencode_profile_json.contains("\"permission\""));
    assert!(opencode_profile_json.contains("\"mcp\""));
    assert!(!opencode_profile_json.contains("apiKey"));

    // Atomic control: `mcp,permissions` only copies MCPs + permissions, not `trustedWorkspaces`.
    let mut scoped_agy = AccountConfig::new(
        "agy-scoped".parse().expect("id"),
        ProviderKind::Agy,
        "Agy Scoped".parse().expect("label"),
    );
    scoped_agy.share_between_accounts = "mcp,permissions".parse().expect("policy");
    let scoped_env = registry
        .adapter_for(ProviderKind::Agy)
        .build_environment(&scoped_agy, profiles_root.path());
    scoped_env
        .prepare(real_home.path())
        .expect("prepare scoped");
    let scoped_settings = fs::read_to_string(
        scoped_env
            .state_root()
            .join(".gemini/antigravity-cli/settings.json"),
    )
    .expect("read scoped settings");
    assert!(scoped_settings.contains("\"mcpServers\""));
    assert!(scoped_settings.contains("\"permissions\""));
    assert!(!scoped_settings.contains("\"trustedWorkspaces\""));

    // `none` disables config merges completely.
    let mut isolated_claude = AccountConfig::new(
        "claude-none".parse().expect("id"),
        ProviderKind::Claude,
        "Claude None".parse().expect("label"),
    );
    isolated_claude.share_between_accounts = toly_core::ShareBetweenAccounts::none();
    let isolated_env = registry
        .adapter_for(ProviderKind::Claude)
        .build_environment(&isolated_claude, profiles_root.path());
    isolated_env
        .prepare(real_home.path())
        .expect("prepare isolated");
    assert!(!isolated_env.state_root().join(".claude.json").exists());
    assert!(!isolated_env.state_root().join("settings.json").exists());
}

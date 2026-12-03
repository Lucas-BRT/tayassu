use super::*;
use crate::*;
use std::fs;
use tempfile::TempDir;
use toly_core::{AccountConfig, ProviderKind, RelativeLink};

#[test]
fn agy_prepares_fake_home_with_shared_symlinks() {
    let real_home = TempDir::new().expect("real home");
    let profiles_root = TempDir::new().expect("profiles root");
    fs::write(real_home.path().join(".gitconfig"), "[user]\nname = test\n")
        .expect("write gitconfig");
    fs::create_dir_all(real_home.path().join(".local/bin")).expect("mkdir .local/bin");
    fs::create_dir_all(real_home.path().join(".gemini/antigravity-cli/skills"))
        .expect("mkdir skills");

    let account = AccountConfig::new(
        "agy-student".parse().expect("id"),
        ProviderKind::Agy,
        "Student".parse().expect("label"),
    );
    let env = AdapterRegistry
        .adapter_for(ProviderKind::Agy)
        .build_environment(&account, profiles_root.path());

    env.prepare(real_home.path()).expect("prepare profile");

    let fake_home = env.profile_dir.join(FAKE_HOME_SUBDIR);
    assert!(fake_home.join(".gitconfig").symlink_metadata().is_ok());
    assert!(fake_home.join(".local/bin").symlink_metadata().is_ok());
    assert!(
        fake_home
            .join(".gemini/antigravity-cli/skills")
            .symlink_metadata()
            .is_ok()
    );
    assert_eq!(env.env_vars[0].0, ENV_HOME);
}

#[test]
fn opencode_gets_stable_service_port_and_keeps_user_override() {
    const OVERRIDE_PORT: u64 = 51_234;
    let profiles_root = tempfile::tempdir().expect("profiles");
    let real_home = tempfile::tempdir().expect("home");
    let account = AccountConfig::new(
        "opencode-a".parse().expect("id"),
        ProviderKind::Opencode,
        "A".parse().expect("label"),
    );
    let adapter = AdapterRegistry.adapter_for(ProviderKind::Opencode);
    let env = adapter.build_environment(&account, profiles_root.path());
    let port = env.service_port.expect("port");
    assert!((50_000..60_000).contains(&port));
    assert_eq!(
        Some(port),
        adapter
            .build_environment(&account, profiles_root.path())
            .service_port
    );

    env.prepare(real_home.path()).expect("prepare");
    let config = env
        .profile_dir
        .join(FAKE_HOME_SUBDIR)
        .join(".config/opencode/service.json");
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config).expect("read")).expect("json");
    assert_eq!(written["port"], u64::from(port));

    std::fs::write(&config, format!(r#"{{"port":{OVERRIDE_PORT}}}"#)).expect("override");
    env.prepare(real_home.path()).expect("prepare again");
    let kept: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config).expect("read")).expect("json");
    assert_eq!(kept["port"], OVERRIDE_PORT);
}

#[cfg(unix)]
#[test]
fn claude_native_profile_links_skills_and_merges_mcp_without_leaking_auth() {
    let real_home = TempDir::new().expect("real home");
    let profiles_root = TempDir::new().expect("profiles");
    fs::create_dir_all(real_home.path().join(".claude/skills/my-skill")).expect("mkdir skill");
    fs::write(real_home.path().join(".claude/CLAUDE.md"), "# Rules\n").expect("write rules");
    fs::write(
        real_home.path().join(".claude.json"),
        r#"{"oauthAccount":{"email":"host@example.com"},"mcpServers":{"neon":{"command":"npx"}}}"#,
    )
    .expect("write host .claude.json");

    let account = AccountConfig::new(
        "claude-clone".parse().expect("id"),
        ProviderKind::Claude,
        "Clone".parse().expect("label"),
    );
    let env = ClaudeAdapter.build_environment(&account, profiles_root.path());
    env.prepare(real_home.path()).expect("prepare claude");

    assert!(env.profile_dir.join("skills/my-skill").is_dir());
    assert!(env.profile_dir.join("CLAUDE.md").is_file());
    let merged: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(env.profile_dir.join(".claude.json")).expect("read merged"),
    )
    .expect("parse merged");
    assert!(merged.get("oauthAccount").is_none());
    assert_eq!(merged["mcpServers"]["neon"]["command"], "npx");
}

#[cfg(unix)]
#[test]
fn agy_fake_home_links_global_gemini_config_mcp_and_hooks() {
    let real_home = TempDir::new().expect("real home");
    let profiles_root = TempDir::new().expect("profiles");
    fs::create_dir_all(real_home.path().join(".gemini/config/plugins")).expect("mkdir plugins");
    fs::write(
        real_home.path().join(".gemini/config/mcp_config.json"),
        r#"{"mcpServers":{"ai-memory":{"command":"ai-memory-mcp"}}}"#,
    )
    .expect("write mcp_config.json");
    fs::write(real_home.path().join(".gemini/config/hooks.json"), "{}").expect("write hooks.json");

    let account = AccountConfig::new(
        "agy-main".parse().expect("id"),
        ProviderKind::Agy,
        "Main".parse().expect("label"),
    );
    let env = AgyAdapter.build_environment(&account, profiles_root.path());
    env.prepare(real_home.path()).expect("prepare agy");

    let fake_home = env.profile_dir.join("home");
    assert!(fake_home.join(".gemini/config/mcp_config.json").is_file());
    assert!(fake_home.join(".gemini/config/hooks.json").is_file());
    assert!(fake_home.join(".gemini/config/plugins").is_dir());
}

#[cfg(unix)]
#[test]
fn fake_home_extends_links_replaces_empty_dirs_and_cleans_removed_links() {
    let real_home = TempDir::new().expect("real home");
    let profiles_root = TempDir::new().expect("profiles");
    fs::create_dir_all(real_home.path().join(".config/gh")).expect("mkdir gh");
    fs::create_dir_all(real_home.path().join(".custom-tool")).expect("mkdir custom");

    let mut account = AccountConfig::new(
        "agy-custom".parse().expect("id"),
        ProviderKind::Agy,
        "Custom".parse().expect("label"),
    );
    account.shared_home_links = vec![RelativeLink::declared(".custom-tool")];
    // Without the rest of the home, a declared path is the only way to reach it.
    account.isolate_tools = true;

    let fake_home = profiles_root.path().join("agy/agy-custom/home");
    // Pre-create an empty skills directory before host skills exist, then populate host skills.
    fs::create_dir_all(fake_home.join(".gemini/antigravity-cli/skills")).expect("empty dir");
    fs::create_dir_all(real_home.path().join(".gemini/antigravity-cli/skills/demo"))
        .expect("host skill");

    let env = AgyAdapter.build_environment(&account, profiles_root.path());
    env.prepare(real_home.path()).expect("prepare");
    assert!(fake_home.join(".config/gh").symlink_metadata().is_err());
    assert!(fake_home.join(".custom-tool").symlink_metadata().is_ok());
    assert!(
        fake_home
            .join(".gemini/antigravity-cli/skills/demo")
            .is_dir()
    );
    assert!(
        env.env_remove
            .iter()
            .any(|key| key == "GNOME_KEYRING_CONTROL"),
        "isolated agy profile should strip GNOME_KEYRING_CONTROL"
    );
    assert!(
        env.env_vars
            .iter()
            .any(|(key, value)| key == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE" && value == "1"),
        "isolated agy profile should force file-based token storage"
    );

    // Removing `.custom-tool` from `shared_home_links` cleans up the stale managed symlink.
    account.shared_home_links.clear();
    let env2 = AgyAdapter.build_environment(&account, profiles_root.path());
    env2.prepare(real_home.path()).expect("re-prepare");
    assert!(fake_home.join(".custom-tool").symlink_metadata().is_err());
}

#[test]
fn isolate_keyring_disables_dbus_and_strips_gnome_keyring() {
    let profiles_root = TempDir::new().expect("profiles");
    let mut account = AccountConfig::new(
        "copilot-iso".parse().expect("id"),
        ProviderKind::Copilot,
        "Copilot".parse().expect("label"),
    );

    let default_env = CopilotAdapter.build_environment(&account, profiles_root.path());
    assert!(
        !default_env
            .env_vars
            .iter()
            .any(|(key, _)| key == "DBUS_SESSION_BUS_ADDRESS"),
        "keyring access stays enabled by default"
    );

    account.isolate_keyring = true;
    let isolated_env = CopilotAdapter.build_environment(&account, profiles_root.path());
    assert!(
        isolated_env
            .env_vars
            .iter()
            .any(|(key, value)| key == "DBUS_SESSION_BUS_ADDRESS" && value == "disabled:"),
        "isolate_keyring must disable D-Bus session bus access"
    );
    assert!(
        isolated_env
            .env_remove
            .iter()
            .any(|key| key == "GNOME_KEYRING_CONTROL"),
        "isolate_keyring must strip GNOME_KEYRING_CONTROL"
    );
}

//! What an account profile takes from the real home, per provider and per [`Sharing`] mode.
//! Every home, login and token here is a fixture.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use toly_core::{AccountConfig, ProviderKind, RelativeLink, Sharing};
use toly_providers::mirror::find_backups;
use toly_providers::{AdapterRegistry, ProfileEnvironment, ProviderError};

/// Content of every fixture holding a host login. It must never be visible in a new profile.
const HOST_LOGIN: &str = "HOST-LOGIN";

/// Content of fixtures a new profile is expected to see.
const SHARED: &str = "shared-fixture";

/// Real-home login locations: provider logins, mixed files and unconfirmed `agy` MCP paths.
const HOST_LOGIN_FILES: &[&str] = &[
    ".claude/.credentials.json",
    ".config/anthropic/credentials/default.json",
    ".codex/auth.json",
    ".copilot/config.json",
    ".copilot/hosts.json",
    ".copilot/providers.json",
    ".gemini/antigravity-cli/antigravity-oauth-token",
    ".gemini/antigravity-cli/mcp/state.json",
    ".gemini/antigravity-cli/mcp_config.json",
    ".config/antigravity/plugin-secrets.json",
    ".config/gcloud/application_default_credentials.json",
    ".config/opencode/service.json",
    ".local/share/opencode/auth.json",
    ".local/share/opencode/opencode.db",
    ".local/share/keyrings/login.keyring",
    ".aws/credentials",
    ".custom-cli/token",
    ".config/custom-cli/token",
    ".local/share/custom-cli/token",
    ".custom-clirc",
];

/// Login of a made-up custom CLI, in the layouts such tools use.
const CUSTOM_LOGIN_PATHS: &[&str] = &[
    ".custom-cli",
    ".config/custom-cli",
    ".local/share/custom-cli",
    ".custom-clirc",
];

/// Credential files in [`HOST_LOGIN_FILES`] that belong to the made-up custom CLI.
const CUSTOM_CLI_LOGIN_FILES: &[&str] = &[
    ".custom-cli/token",
    ".config/custom-cli/token",
    ".local/share/custom-cli/token",
    ".custom-clirc",
];

/// Cloud credential files that `opencode` reads, but `agy` and custom CLIs do not.
const AWS_LOGIN_FILE: &str = ".aws/credentials";

/// Fixture logins that are not a way for `provider` to sign in.
fn unrelated_logins(provider: ProviderKind) -> Vec<&'static str> {
    let custom_cli = CUSTOM_CLI_LOGIN_FILES.iter().copied();
    match provider {
        ProviderKind::Agy => custom_cli.chain([AWS_LOGIN_FILE]).collect(),
        ProviderKind::Opencode => custom_cli.collect(),
        ProviderKind::Custom => vec![
            AWS_LOGIN_FILE,
            ".config/gcloud/application_default_credentials.json",
        ],
        _ => Vec::new(),
    }
}

/// Ordinary tools and documents that every new account sees by default.
const OTHER_TOOL_FILES: &[&str] = &[".npmrc", ".config/other-tool/config", "Documents/notes"];

/// Tooling shared with every fake-`HOME` account.
const TOOLING_FILES: &[&str] = &[
    ".gitconfig",
    ".ssh/config",
    ".config/gh/config.yml",
    ".cargo/config.toml",
    ".rustup/settings.toml",
];

/// Skills, instructions and MCP files shared with new `agy` accounts.
const AGY_SHARED_FILES: &[&str] = &[
    ".agents/skills/a/SKILL.md",
    ".gemini/skills/b/SKILL.md",
    ".gemini/antigravity-cli/skills/c/SKILL.md",
    ".gemini/config/skills/d/SKILL.md",
    ".gemini/config/plugins/e/plugin.json",
    ".gemini/config/mcp_config.json",
    ".gemini/config/hooks.json",
    ".gemini/GEMINI.md",
];

/// Skills and instructions shared with new `opencode` accounts.
const OPENCODE_SHARED_FILES: &[&str] = &[
    ".agents/skills/a/SKILL.md",
    ".claude/skills/b/SKILL.md",
    ".config/opencode/skills/c/SKILL.md",
    ".config/opencode/agents/d.md",
    ".config/opencode/commands/e.md",
    ".config/opencode/AGENTS.md",
];

fn write(home: &Path, rel: &str, content: &str) {
    let path = home.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("create fixture dir");
    fs::write(path, content).expect("write fixture");
}

/// A real home with a login in every known location, next to everything that may be shared.
struct Fixture {
    home: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let home = TempDir::new().expect("home");
        for rel in HOST_LOGIN_FILES {
            write(home.path(), rel, HOST_LOGIN);
        }
        for rel in TOOLING_FILES
            .iter()
            .chain(AGY_SHARED_FILES)
            .chain(OPENCODE_SHARED_FILES)
        {
            write(home.path(), rel, SHARED);
        }
        // Files mixing a login with MCP configuration or settings.
        let mixed = |login_key: &str, mcp_key: &str| {
            format!(r#"{{"{login_key}":"{HOST_LOGIN}","{mcp_key}":{{"tool":{{"c":"x"}}}}}}"#)
        };
        for (rel, login_key, mcp_key) in [
            (".claude.json", "oauthAccount", "mcpServers"),
            (".claude/settings.json", "apiKeyHelper", "hooks"),
            (".gemini/settings.json", "apiKey", "mcpServers"),
            (".gemini/antigravity-cli/settings.json", "auth", "mcp"),
            (".config/opencode/opencode.json", "provider", "mcp"),
            (".copilot/mcp-config.json", "token", "mcpServers"),
        ] {
            write(home.path(), rel, &mixed(login_key, mcp_key));
        }
        write(
            home.path(),
            ".codex/config.toml",
            &format!(
                "model_provider = \"corp\"\ncli_auth_credentials_store = \"keyring\"\n\
                 approval_policy = \"never\"\n\
                 [model_providers.corp]\nexperimental_bearer_token = \"{HOST_LOGIN}\"\n\
                 [mcp_servers.tool]\ncommand = \"x\"\n"
            ),
        );
        Self { home }
    }

    fn path(&self) -> &Path {
        self.home.path()
    }

    fn profile(&self, account: &AccountConfig) -> ProfileEnvironment {
        AdapterRegistry
            .adapter_for(account.provider)
            .build_environment(account, &self.path().join(".local/share/toly/profiles"))
    }

    fn prepared(&self, account: &AccountConfig) -> ProfileEnvironment {
        let env = self.profile(account);
        env.prepare(self.path()).expect("prepare");
        env
    }
}

/// Asserts that no host login can be read or written through the profile.
fn assert_no_host_login(env: &ProfileEnvironment) {
    let root = env.state_root();
    for rel in HOST_LOGIN_FILES {
        assert_ne!(
            fs::read_to_string(root.join(rel)).ok().as_deref(),
            Some(HOST_LOGIN),
            "{rel} is visible in {}",
            root.display()
        );
    }
    assert_tree_has_no_login(&root);
}

/// Follows links, so that a linked directory is inspected too.
fn assert_tree_has_no_login(dir: &Path) {
    for entry in fs::read_dir(dir).expect("read profile dir").flatten() {
        let path = entry.path();
        if path.is_dir() {
            assert_tree_has_no_login(&path);
        } else if let Ok(content) = fs::read_to_string(&path) {
            assert!(!content.contains(HOST_LOGIN), "login in {}", path.display());
        }
    }
}

fn owned(paths: &[&'static str]) -> Vec<RelativeLink> {
    paths
        .iter()
        .map(|path| RelativeLink::declared(path))
        .collect()
}

fn account(id: &str, provider: ProviderKind) -> AccountConfig {
    AccountConfig::new(
        id.parse().expect("id"),
        provider,
        id.parse().expect("label"),
    )
}

fn legacy(id: &str, provider: ProviderKind) -> AccountConfig {
    let mut account = account(id, provider);
    account.sharing = Sharing::Legacy;
    account.mirror_home = true;
    account
}

fn env_value<'a>(env: &'a ProfileEnvironment, name: &str) -> Option<&'a str> {
    env.env_vars
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn assert_removes(env: &ProfileEnvironment, names: &[&str]) {
    for name in names {
        assert!(env.env_remove.iter().any(|key| key == name), "keeps {name}");
    }
}

fn assert_visible(env: &ProfileEnvironment, files: &[&str]) {
    for rel in files {
        assert_eq!(
            fs::read_to_string(env.state_root().join(rel))
                .ok()
                .as_deref(),
            Some(SHARED),
            "{rel} should be shared"
        );
    }
}

fn json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).expect("read json")).expect("parse json")
}

#[test]
fn new_accounts_see_no_host_login_for_any_provider() {
    for provider in ProviderKind::ALL.iter().copied() {
        let fixture = Fixture::new();
        // Files that are not a login of this provider are ordinary tool files for it.
        for rel in unrelated_logins(provider) {
            fs::remove_file(fixture.path().join(rel)).expect("remove unrelated fixture");
        }
        let mut new = account("new", provider);
        if provider == ProviderKind::Custom {
            new.login_paths = owned(CUSTOM_LOGIN_PATHS);
        }
        let env = fixture.prepared(&new);
        assert_no_host_login(&env);
        assert_eq!(
            find_backups(&env.state_root()),
            Vec::<PathBuf>::new(),
            "{provider}"
        );
    }
}

#[test]
fn new_claude_account_has_private_credential_sources() {
    let fixture = Fixture::new();
    write(fixture.path(), ".claude/rules/style.md", SHARED);
    write(fixture.path(), ".claude/skills/a/SKILL.md", SHARED);
    let env = fixture.prepared(&account("new", ProviderKind::Claude));
    assert_visible(&env, &["rules/style.md", "skills/a/SKILL.md"]);
    let anthropic = env.profile_dir.join("anthropic").display().to_string();
    assert_eq!(env_value(&env, "ANTHROPIC_CONFIG_DIR"), Some(&*anthropic));
    assert_removes(
        &env,
        &[
            "ANTHROPIC_PROFILE",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_USE_BEDROCK",
        ],
    );
    assert!(json(&env.profile_dir.join(".claude.json"))["mcpServers"].is_object());
    assert!(json(&env.profile_dir.join("settings.json"))["hooks"].is_object());
}

#[test]
fn new_codex_account_copies_only_allowed_config_keys() {
    let fixture = Fixture::new();
    let env = fixture.prepared(&account("new", ProviderKind::Codex));
    let config = fs::read_to_string(env.profile_dir.join("config.toml")).expect("seeded");
    assert!(config.contains("[mcp_servers.tool]"), "{config}");
    assert!(config.contains("approval_policy"), "{config}");
    for dropped in ["model_provider", "cli_auth_credentials_store"] {
        assert!(!config.contains(dropped), "{config}");
    }
    assert_removes(&env, &["CODEX_ACCESS_TOKEN", "OPENAI_API_KEY"]);
}

#[test]
fn new_codex_account_skips_an_unparseable_config() {
    let fixture = Fixture::new();
    write(fixture.path(), ".codex/config.toml", "not = = toml");
    let env = fixture.prepared(&account("new", ProviderKind::Codex));
    assert!(!env.profile_dir.join("config.toml").exists());
}

#[test]
fn existing_codex_account_merges_host_config_updates_without_clobbering_profile_entries() {
    let fixture = Fixture::new();
    let codex = account("existing", ProviderKind::Codex);
    let profile_config = fixture.profile(&codex).profile_dir.join("config.toml");
    fs::create_dir_all(profile_config.parent().expect("parent")).expect("profile dir");
    fs::write(
        &profile_config,
        r#"
approval_policy = "never"

[features]
tui_extensions_statusline = true

[mcp_servers.toly_statusline]
command = "toly"
"#,
    )
    .expect("profile config");

    write(
        fixture.path(),
        ".codex/config.toml",
        r#"
approval_policy = "on-request"
mcp_oauth_credentials_store = "file"
cli_auth_credentials_store = "file"
model_provider = "custom"

[features.code_mode]
direct_only_tool_namespaces = ["mcp__gortex", "gortex"]

[mcp_servers.gortex]
command = "gortex"
args = ["mcp"]
"#,
    );

    let env = fixture.prepared(&codex);
    let merged: toml::Table =
        toml::from_str(&fs::read_to_string(env.profile_dir.join("config.toml")).expect("merged"))
            .expect("valid toml");

    assert_eq!(
        merged.get("approval_policy").and_then(toml::Value::as_str),
        Some("never")
    );
    assert_eq!(
        merged
            .get("mcp_oauth_credentials_store")
            .and_then(toml::Value::as_str),
        Some("file")
    );
    assert!(!merged.contains_key("cli_auth_credentials_store"));
    assert!(!merged.contains_key("model_provider"));

    let features = merged["features"].as_table().expect("features");
    assert_eq!(features["tui_extensions_statusline"].as_bool(), Some(true));
    let code_mode = features["code_mode"].as_table().expect("code_mode");
    assert!(code_mode.contains_key("direct_only_tool_namespaces"));

    let servers = merged["mcp_servers"].as_table().expect("mcp_servers");
    assert!(servers.contains_key("toly_statusline"));
    assert!(servers.contains_key("gortex"));
}

#[test]
fn new_copilot_account_shares_the_host_gh_configuration_by_default() {
    let fixture = Fixture::new();
    write(fixture.path(), ".copilot/copilot-instructions.md", SHARED);
    let env = fixture.prepared(&account("new", ProviderKind::Copilot));
    assert_eq!(env_value(&env, "GH_CONFIG_DIR"), None);
    assert_visible(&env, &["copilot-instructions.md"]);
    assert_removes(&env, &["GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN"]);
    assert!(json(&env.profile_dir.join("mcp-config.json"))["token"].is_null());
}

#[test]
fn isolating_tools_gives_every_provider_a_private_gh_configuration() {
    let fixture = Fixture::new();
    for provider in [
        ProviderKind::Agy,
        ProviderKind::Claude,
        ProviderKind::Codex,
        ProviderKind::Copilot,
        ProviderKind::Opencode,
        ProviderKind::Custom,
    ] {
        let mut isolated = account(&format!("isolated-{provider}"), provider);
        isolated.isolate_tools = true;
        let env = fixture.prepared(&isolated);
        let private_gh = env.profile_dir.join("gh").display().to_string();
        assert_eq!(env_value(&env, "GH_CONFIG_DIR"), Some(&*private_gh));
    }
}

#[test]
fn isolating_tools_leaves_the_tooling_list_out_of_a_fake_home() {
    let fixture = Fixture::new();
    let mut custom = account("isolated", ProviderKind::Custom);
    let shared = fixture.prepared(&custom);
    assert_visible(&shared, TOOLING_FILES);
    custom.isolate_tools = true;
    let env = fixture.prepared(&custom);
    for rel in TOOLING_FILES {
        assert!(
            !env.state_root().join(rel).exists(),
            "{rel} is still linked"
        );
        assert!(fixture.path().join(rel).exists(), "host {rel} was removed");
    }
}

#[test]
fn new_accounts_share_every_other_tool_by_default() {
    let fixture = Fixture::new();
    for rel in OTHER_TOOL_FILES {
        write(fixture.path(), rel, SHARED);
    }
    for provider in [
        ProviderKind::Agy,
        ProviderKind::Opencode,
        ProviderKind::Custom,
    ] {
        let mut new = account(&format!("new-{provider}"), provider);
        if provider == ProviderKind::Custom {
            new.login_paths = owned(CUSTOM_LOGIN_PATHS);
        }
        let env = fixture.prepared(&new);
        assert_visible(&env, TOOLING_FILES);
        assert_visible(&env, OTHER_TOOL_FILES);
        assert!(
            !env.state_root()
                .join(".config/anthropic/credentials/default.json")
                .exists(),
            "{provider} sees another provider's login"
        );
    }
}

#[test]
fn a_custom_login_path_stays_private_to_the_account() {
    let fixture = Fixture::new();
    let mut custom = account("new", ProviderKind::Custom);
    custom.login_paths = owned(CUSTOM_LOGIN_PATHS);
    let env = fixture.prepared(&custom);
    for rel in CUSTOM_LOGIN_PATHS {
        assert!(!env.state_root().join(rel).exists(), "{rel} is shared");
    }

    write(
        &env.state_root(),
        ".config/custom-cli/token",
        "PROFILE-LOGIN",
    );
    let env = fixture.prepared(&custom);
    let token = env.state_root().join(".config/custom-cli/token");
    assert_eq!(fs::read_to_string(token).expect("token"), "PROFILE-LOGIN");
    assert_eq!(find_backups(&env.state_root()), Vec::<PathBuf>::new());
    let host = fixture.path().join(".config/custom-cli/token");
    assert_eq!(fs::read_to_string(host).expect("host"), HOST_LOGIN);
}

#[test]
fn shared_mirroring_never_replaces_a_profile_entry() {
    let fixture = Fixture::new();
    let new = account("new", ProviderKind::Agy);
    let env = fixture.prepared(&new);
    write(&env.state_root(), "Documents/notes", "PROFILE");
    write(fixture.path(), "Documents/notes", SHARED);
    let env = fixture.prepared(&new);
    let kept = env.state_root().join("Documents/notes");
    assert_eq!(fs::read_to_string(kept).expect("notes"), "PROFILE");
    assert_eq!(find_backups(&env.state_root()), Vec::<PathBuf>::new());
}

#[test]
fn isolated_agy_account_shares_only_the_allowlist() {
    let fixture = Fixture::new();
    write(fixture.path(), "Documents/notes", SHARED);
    let mut isolated = account("new", ProviderKind::Agy);
    isolated.isolate_tools = true;
    let env = fixture.prepared(&isolated);
    assert_visible(&env, AGY_SHARED_FILES);
    assert!(!env.state_root().join("Documents").exists());
    assert_removes(&env, &["AGY_ADC_AUTH", "GOOGLE_APPLICATION_CREDENTIALS"]);
    let settings = env
        .state_root()
        .join(".gemini/antigravity-cli/settings.json");
    assert!(json(&settings)["mcp"].is_object());
}

#[test]
fn new_opencode_account_filters_its_mixed_config() {
    let fixture = Fixture::new();
    let env = fixture.prepared(&account("new", ProviderKind::Opencode));
    assert_visible(&env, TOOLING_FILES);
    assert_visible(&env, OPENCODE_SHARED_FILES);
    assert_removes(&env, &["OPENCODE_DB", "OPENCODE_CONFIG", "AWS_PROFILE"]);
    let config = json(&env.state_root().join(".config/opencode/opencode.json"));
    assert!(config["mcp"].is_object());
    assert!(config["provider"].is_null());
}

#[test]
fn custom_account_without_a_login_path_does_not_share_the_home() {
    let fixture = Fixture::new();
    write(fixture.path(), ".my-notes/a", SHARED);
    let mut custom = account("new", ProviderKind::Custom);
    let env = fixture.prepared(&custom);
    assert_visible(&env, TOOLING_FILES);
    assert!(!env.state_root().join(".my-notes").exists());
    assert!(!env.state_root().join(".agents").exists());

    custom.shared_home_links = owned(&[".my-notes"]);
    let env = fixture.prepared(&custom);
    assert_visible(&env, &[".my-notes/a"]);
}

#[test]
fn declared_paths_cannot_expose_a_known_login() {
    let fixture = Fixture::new();
    for (provider, path) in [
        (ProviderKind::Agy, ".gemini"),
        (ProviderKind::Agy, ".config/antigravity"),
        (ProviderKind::Opencode, ".local/share"),
        (ProviderKind::Opencode, ".config/opencode/opencode.json"),
        (ProviderKind::Opencode, ".aws/credentials"),
        (ProviderKind::Custom, ".local/share/keyrings"),
        (ProviderKind::Custom, ".local/share/toly/profiles"),
    ] {
        let mut account = account("new", provider);
        account.shared_home_links = owned(&[path]);
        assert!(
            matches!(
                fixture.profile(&account).prepare(fixture.path()),
                Err(ProviderError::SharedLinkExposesLogin { .. })
            ),
            "{provider} accepted {path}"
        );
    }
}

#[test]
fn a_login_in_a_new_profile_is_never_moved_or_relinked() {
    let fixture = Fixture::new();
    let host = fixture.path();
    fs::remove_dir_all(host.join(".custom-cli")).expect("host starts logged out");
    let custom = account("new", ProviderKind::Custom);
    let env = fixture.prepared(&custom);
    let root = env.state_root();
    write(&root, ".custom-cli/token", "profile-login");
    write(&root, ".custom-clirc", "profile-login");

    // The host logs in afterwards.
    write(host, ".custom-cli/token", HOST_LOGIN);
    env.prepare(host).expect("prepare again");

    for rel in [".custom-cli/token", ".custom-clirc"] {
        assert_eq!(
            fs::read_to_string(root.join(rel)).expect("login"),
            "profile-login"
        );
    }
    assert_eq!(find_backups(&root), Vec::<PathBuf>::new());
    assert_eq!(
        fs::read_to_string(host.join(".custom-cli/token")).expect("host"),
        HOST_LOGIN
    );
}

#[test]
fn legacy_accounts_keep_mirroring_and_conflict_handling() {
    let fixture = Fixture::new();
    let host = fixture.path();
    let old = legacy("old", ProviderKind::Custom);
    let root = fixture.profile(&old).state_root();
    write(&root, ".custom-cli/token", "older-profile-login");

    let env = fixture.prepared(&old);

    assert_eq!(
        fs::read_to_string(root.join(".custom-clirc")).expect("mirrored"),
        HOST_LOGIN
    );
    assert_eq!(
        fs::read_to_string(root.join(".custom-cli/token")).expect("relinked"),
        HOST_LOGIN
    );
    assert_eq!(find_backups(&env.state_root()).len(), 1);
    assert_eq!(
        fs::read_to_string(host.join(".custom-clirc")).expect("host"),
        HOST_LOGIN
    );
}

#[test]
fn legacy_accounts_keep_their_environment_and_seed_files() {
    let fixture = Fixture::new();
    let claude = fixture.prepared(&legacy("old-claude", ProviderKind::Claude));
    assert_eq!(env_value(&claude, "ANTHROPIC_CONFIG_DIR"), None);
    let copilot = fixture.prepared(&legacy("old-copilot", ProviderKind::Copilot));
    assert_eq!(env_value(&copilot, "GH_CONFIG_DIR"), None);
    let opencode = fixture.prepared(&legacy("old-opencode", ProviderKind::Opencode));
    assert!(!opencode.env_remove.iter().any(|key| key == "AWS_PROFILE"));
    let codex = fixture.prepared(&legacy("old-codex", ProviderKind::Codex));
    assert_eq!(
        fs::read(codex.profile_dir.join("config.toml")).expect("profile"),
        fs::read(fixture.path().join(".codex/config.toml")).expect("host")
    );
    let mut agy = legacy("old-agy", ProviderKind::Agy);
    agy.mirror_home = false;
    let agy = fixture.prepared(&agy);
    assert!(
        agy.state_root()
            .join(".gemini/antigravity-cli/mcp")
            .exists()
    );
}

#[test]
fn recreating_a_legacy_profile_drops_its_links_to_the_host() {
    let fixture = Fixture::new();
    fixture.prepared(&legacy("reused", ProviderKind::Custom));

    let env = fixture.prepared(&account("reused", ProviderKind::Custom));

    assert_no_host_login(&env);
    for rel in HOST_LOGIN_FILES {
        assert_eq!(
            fs::read_to_string(fixture.path().join(rel)).expect("host intact"),
            HOST_LOGIN
        );
    }
}

#[test]
fn the_link_a_migration_leaves_never_exposes_the_profiles() {
    let fixture = Fixture::new();
    let data = fixture.path().join(".local/share/toly");
    fs::create_dir_all(data.join("profiles")).expect("data root");
    let legacy = fixture.path().join(".local/share/tayassu");
    std::os::unix::fs::symlink(&data, &legacy).expect("legacy link");
    write(fixture.path(), ".config/tayassu/config.toml", SHARED);
    let place = |account: &AccountConfig| {
        AdapterRegistry
            .adapter_for(account.provider)
            .build_environment(account, &data.join("profiles"))
    };

    let shared = place(&account("new", ProviderKind::Agy));
    shared.prepare(fixture.path()).expect("prepare");
    for rel in [
        ".local/share/tayassu",
        ".local/share/toly",
        ".config/tayassu",
    ] {
        assert!(!shared.state_root().join(rel).exists(), "{rel} is shared");
    }

    let mut declared = account("declared", ProviderKind::Custom);
    declared.shared_home_links = owned(&[".local/share/tayassu"]);
    assert!(matches!(
        place(&declared).prepare(fixture.path()),
        Err(ProviderError::SharedLinkExposesLogin { .. })
    ));
}

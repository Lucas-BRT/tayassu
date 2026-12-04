//! Files a profile starts with, and settings merged into it.

use crate::error::ProviderError;
use crate::isolation::files::write_bytes_atomic;
use crate::isolation::strategy::{JsonKeyMerge, SharedLink, TomlKeyMerge};
use serde_json::{Map, Value};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use toly_core::{RelativeLink, ShareBetweenAccounts};

/// Config file (relative to the fake `HOME`) where `opencode` stores its managed-service port.
pub const OPENCODE_SERVICE_CONFIG: &str = ".config/opencode/service.json";

/// JSON key holding the managed-service port inside [`OPENCODE_SERVICE_CONFIG`].
const SERVICE_PORT_KEY: &str = "port";

/// File extension of seed files that can be reduced to selected keys.
const TOML_EXTENSION: &str = "toml";

pub(in crate::isolation) fn seed_missing_files(
    state_root: &Path,
    real_home: &Path,
    seed_files: &[SharedLink],
    toml_keys: Option<&[&str]>,
    notices: &mut Vec<String>,
) -> Result<(), ProviderError> {
    for seed in seed_files {
        let src_rel = seed.source_rel.as_path();
        let dst_rel = seed.dest_rel.as_path();
        let source_path = real_home.join(src_rel);
        let dest_path = state_root.join(dst_rel);
        if !source_path.is_file() || dest_path.symlink_metadata().is_ok() {
            continue;
        }
        let mut bytes = fs::read(&source_path).map_err(|source| ProviderError::Io {
            path: source_path.clone(),
            source,
        })?;
        if let Some(keys) = toml_keys
            && dst_rel.extension().is_some_and(|ext| ext == TOML_EXTENSION)
        {
            let Some(filtered) = filter_toml_keys(&bytes, keys) else {
                // The parse error is not logged: it quotes the file, which can hold tokens.
                notices.push(format!(
                    "did not copy '{}': it is not valid TOML",
                    source_path.display()
                ));
                continue;
            };
            bytes = filtered;
        }
        write_bytes_atomic(&dest_path, &bytes)?;
    }
    Ok(())
}

/// Returns the TOML document in `bytes` reduced to the top-level `keys`, or `None` when it
/// cannot be parsed.
fn filter_toml_keys(bytes: &[u8], keys: &[&str]) -> Option<Vec<u8>> {
    let mut table: toml::Table = toml::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
    table.retain(|key, _| keys.contains(&key));
    toml::to_string_pretty(&table).ok().map(String::into_bytes)
}

/// The settings of a JSON file, by their top-level names.
type Settings = Map<String, Value>;

impl JsonKeyMerge {
    /// What the file of the real home has to share: the listed keys that hold something.
    /// A file that is missing or cannot be understood has nothing.
    fn shared_settings(&self, real_home: &Path) -> Settings {
        let path = real_home.join(RelativeLink::declared(self.source_rel));
        let read = path.is_file().then(|| fs::read_to_string(path).ok());
        let Some(Ok(Value::Object(mut all))) = read.flatten().map(|raw| serde_json::from_str(&raw))
        else {
            return Settings::new();
        };
        self.keys
            .iter()
            .filter_map(|&key| all.remove_entry(key))
            .filter(|(_, value)| holds_something(value))
            .collect()
    }

    /// The settings of the profile file at `path` that more may be added to. `None`
    /// leaves it as it is: a link, a directory, a file that is not a JSON object, or
    /// nothing where nothing is to be created.
    fn own_settings(&self, path: &Path) -> Result<Option<Settings>, ProviderError> {
        let io_error = |source| ProviderError::Io {
            path: path.to_path_buf(),
            source,
        };
        match path.symlink_metadata() {
            // A link is not a file here, so it is never written through.
            Ok(meta) if meta.is_file() => {
                let raw = fs::read_to_string(path).map_err(io_error)?;
                Ok(serde_json::from_str(&raw).ok())
            }
            Ok(_) => Ok(None),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Ok(self.create_if_missing.then(Settings::new))
            }
            Err(error) => Err(io_error(error)),
        }
    }
}

/// Whether `value` is worth carrying over: not null, and not an empty object or list.
fn holds_something(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Object(map) => !map.is_empty(),
        Value::Array(list) => !list.is_empty(),
        _ => true,
    }
}

/// Adds to `own` what it does not have of `shared`: a missing setting whole, and the
/// missing entries of a setting that is an object on both sides. What `own` has always
/// stays. Returns whether anything was added.
fn add_missing(own: &mut Settings, shared: Settings) -> bool {
    let mut added = false;
    for (key, value) in shared {
        match (own.get_mut(&key), value) {
            (None, value) => {
                own.insert(key, value);
                added = true;
            }
            (Some(Value::Object(entries)), Value::Object(more)) => {
                for (name, entry) in more {
                    if !entries.contains_key(&name) {
                        entries.insert(name, entry);
                        added = true;
                    }
                }
            }
            _ => {}
        }
    }
    added
}

/// Adds to a JSON file of the profile at `state_root` what the same file of the real
/// home has to share, writing it only if that added something.
pub(in crate::isolation) fn merge_json_keys(
    state_root: &Path,
    real_home: &Path,
    merge: &JsonKeyMerge,
    share: ShareBetweenAccounts,
) -> Result<(), ProviderError> {
    let mut shared = merge.shared_settings(real_home);
    shared.retain(|key, _| share.allows_key(key));
    if shared.is_empty() {
        return Ok(());
    }
    let path = state_root.join(RelativeLink::declared(merge.dest_rel));
    let Some(mut own) = merge.own_settings(&path)? else {
        return Ok(());
    };
    if !add_missing(&mut own, shared) {
        return Ok(());
    }
    let body = serde_json::to_vec_pretty(&own).map_err(|error| ProviderError::Io {
        path: path.clone(),
        source: error.into(),
    })?;
    write_bytes_atomic(&path, &body)
}

impl TomlKeyMerge {
    /// What the TOML file of the real home has to share: the listed top-level keys that hold
    /// something. A file that is missing or cannot be parsed has nothing.
    fn shared_settings(&self, real_home: &Path) -> toml::Table {
        let path = real_home.join(RelativeLink::declared(self.source_rel));
        let Some(raw) = path
            .is_file()
            .then(|| fs::read_to_string(path).ok())
            .flatten()
        else {
            return toml::Table::new();
        };
        let Ok(mut all) = toml::from_str::<toml::Table>(&raw) else {
            return toml::Table::new();
        };
        self.keys
            .iter()
            .filter_map(|&key| all.remove(key).map(|value| (key.to_owned(), value)))
            .filter(|(_, value)| toml_holds_something(value))
            .collect()
    }

    /// The settings of the profile TOML file at `path` that more may be added to. `None`
    /// leaves it as it is: a link, a directory, an unparseable file, or nothing where
    /// nothing is to be created.
    fn own_settings(&self, path: &Path) -> Result<Option<toml::Table>, ProviderError> {
        let io_error = |source| ProviderError::Io {
            path: path.to_path_buf(),
            source,
        };
        match path.symlink_metadata() {
            // A link is not a file here, so it is never written through.
            Ok(meta) if meta.is_file() => {
                let raw = fs::read_to_string(path).map_err(io_error)?;
                Ok(toml::from_str(&raw).ok())
            }
            Ok(_) => Ok(None),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Ok(self.create_if_missing.then(toml::Table::new))
            }
            Err(error) => Err(io_error(error)),
        }
    }
}

/// Whether a TOML `value` is worth carrying over: not an empty table or array.
fn toml_holds_something(value: &toml::Value) -> bool {
    match value {
        toml::Value::Table(table) => !table.is_empty(),
        toml::Value::Array(list) => !list.is_empty(),
        _ => true,
    }
}

/// Recursively adds to `own` what it does not have of `shared`: a missing key whole, and the
/// missing entries of a key that is a table on both sides. What `own` has always stays.
/// Returns whether anything was added.
fn add_missing_toml(own: &mut toml::Table, shared: toml::Table) -> bool {
    let mut added = false;
    for (key, value) in shared {
        match (own.get_mut(&key), value) {
            (None, value) => {
                own.insert(key, value);
                added = true;
            }
            (Some(toml::Value::Table(entries)), toml::Value::Table(more)) => {
                if add_missing_toml(entries, more) {
                    added = true;
                }
            }
            _ => {}
        }
    }
    added
}

/// Adds to a TOML file of the profile at `state_root` what the same file of the real
/// home has to share, writing it only if that added something.
pub(in crate::isolation) fn merge_toml_keys(
    state_root: &Path,
    real_home: &Path,
    merge: &TomlKeyMerge,
    share: ShareBetweenAccounts,
) -> Result<(), ProviderError> {
    let mut shared = merge.shared_settings(real_home);
    shared.retain(|key, _| share.allows_key(key));
    if shared.is_empty() {
        return Ok(());
    }
    let path = state_root.join(RelativeLink::declared(merge.dest_rel));
    let Some(mut own) = merge.own_settings(&path)? else {
        return Ok(());
    };
    if !add_missing_toml(&mut own, shared) {
        return Ok(());
    }
    let body = toml::to_string_pretty(&own).map_err(|error| ProviderError::Io {
        path: path.clone(),
        source: std::io::Error::new(ErrorKind::InvalidData, error),
    })?;
    write_bytes_atomic(&path, body.as_bytes())
}

/// Writes `port` into the service config at `path`, keeping any existing port or other keys.
pub(in crate::isolation) fn write_service_port(
    path: &Path,
    port: u16,
) -> Result<(), ProviderError> {
    let io_err = |source| ProviderError::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut config: serde_json::Map<String, serde_json::Value> = match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).map_err(|err| io_err(err.into()))?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(err) => return Err(io_err(err)),
    };
    if config.contains_key(SERVICE_PORT_KEY) {
        return Ok(());
    }
    config.insert(SERVICE_PORT_KEY.to_owned(), port.into());
    let body = serde_json::to_vec_pretty(&config).map_err(|e| io_err(e.into()))?;
    write_bytes_atomic(path, &body)
}

#[cfg(test)]
mod service_config_tests {
    use super::*;

    /// Managed port used in configuration fixtures.
    const TEST_PORT: u16 = 50_000;

    #[test]
    fn invalid_service_config_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.json");
        for invalid in ["{", "[]", "null"] {
            fs::write(&path, invalid).unwrap();
            assert!(write_service_port(&path, TEST_PORT).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn adding_port_preserves_existing_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.json");
        fs::write(&path, r#"{"enabled":false}"#).unwrap();
        write_service_port(&path, TEST_PORT).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(
            saved,
            serde_json::json!({"enabled": false, "port": TEST_PORT})
        );
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    /// Where the fixtures keep the file of the real home and the one of the profile.
    const SOURCE: &str = "host.json";
    const DESTINATION: &str = "nested/profile.json";

    /// The keys the fixtures merge.
    const KEYS: &[&str] = &["mcpServers", "theme", "list"];

    struct Fixture {
        home: TempDir,
        profile: TempDir,
    }

    impl Fixture {
        fn new(source: Option<&str>) -> Self {
            let fixture = Self {
                home: TempDir::new().expect("home"),
                profile: TempDir::new().expect("profile"),
            };
            if let Some(source) = source {
                fs::write(fixture.home.path().join(SOURCE), source).expect("source");
            }
            fixture
        }

        fn destination(&self) -> std::path::PathBuf {
            self.profile.path().join(DESTINATION)
        }

        fn existing(self, destination: &str) -> Self {
            let path = self.destination();
            fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            fs::write(path, destination).expect("destination");
            self
        }

        fn merge(&self, create_if_missing: bool) -> Result<(), ProviderError> {
            merge_json_keys(
                self.profile.path(),
                self.home.path(),
                &JsonKeyMerge {
                    source_rel: SOURCE,
                    dest_rel: DESTINATION,
                    keys: KEYS,
                    create_if_missing,
                },
                ShareBetweenAccounts::all(),
            )
        }

        fn text(&self) -> String {
            fs::read_to_string(self.destination()).expect("destination")
        }

        fn json(&self) -> Value {
            serde_json::from_str(&self.text()).expect("json")
        }
    }

    #[test]
    fn a_missing_destination_gets_only_the_listed_keys_that_hold_something() {
        let fixture = Fixture::new(Some(
            r#"{"mcpServers":{"a":1},"theme":"dark","list":[],"token":"secret"}"#,
        ));

        fixture.merge(true).expect("merge");

        assert_eq!(fixture.json(), json!({"mcpServers":{"a":1},"theme":"dark"}));
    }

    #[test]
    fn nothing_is_created_without_something_to_merge_or_leave_to_create() {
        for source in [
            None,
            Some("{"),
            Some("[1]"),
            Some(r#"{"token":"secret"}"#),
            Some(r#"{"mcpServers":{},"theme":null,"list":[]}"#),
        ] {
            let fixture = Fixture::new(source);
            fixture.merge(true).expect("merge");
            assert!(!fixture.destination().exists(), "{source:?}");
        }
        let fixture = Fixture::new(Some(r#"{"theme":"dark"}"#));
        fixture.merge(false).expect("merge");
        assert!(!fixture.destination().exists());
    }

    #[test]
    fn what_the_profile_has_wins_and_objects_only_gain_new_entries() {
        let fixture = Fixture::new(Some(
            r#"{"mcpServers":{"a":"host","b":"host"},"theme":"host","list":["host"]}"#,
        ))
        .existing(r#"{"mcpServers":{"a":"mine"},"theme":{"mine":1},"other":true}"#);

        fixture.merge(false).expect("merge");

        assert_eq!(
            fixture.json(),
            json!({
                "mcpServers": {"a": "mine", "b": "host"},
                "theme": {"mine": 1},
                "list": ["host"],
                "other": true
            })
        );
    }

    #[test]
    fn a_destination_that_gains_nothing_is_not_rewritten() {
        // Compact text that a rewrite would indent.
        let mine = r#"{"mcpServers":{"a":"mine"},"theme":"mine"}"#;
        let fixture =
            Fixture::new(Some(r#"{"mcpServers":{"a":"host"},"theme":"host"}"#)).existing(mine);

        fixture.merge(true).expect("merge");

        assert_eq!(fixture.text(), mine);
    }

    #[test]
    fn a_destination_that_is_not_an_object_is_left_as_it_is() {
        for mine in ["{", "[1]", "null", ""] {
            let fixture = Fixture::new(Some(r#"{"theme":"dark"}"#)).existing(mine);
            fixture.merge(true).expect("merge");
            assert_eq!(fixture.text(), mine);
        }
        let fixture = Fixture::new(Some(r#"{"theme":"dark"}"#));
        fs::create_dir_all(fixture.destination()).expect("directory");
        fixture.merge(true).expect("merge");
        assert!(fixture.destination().is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_destination_is_never_written_through() {
        let fixture = Fixture::new(Some(r#"{"theme":"dark"}"#));
        let target = fixture.home.path().join("shared.json");
        fs::write(&target, "{}").expect("target");
        let link = fixture.destination();
        fs::create_dir_all(link.parent().expect("parent")).expect("directory");
        std::os::unix::fs::symlink(&target, &link).expect("link");

        fixture.merge(true).expect("merge");

        assert_eq!(fs::read_to_string(&target).expect("target"), "{}");
        assert!(link.symlink_metadata().expect("link").is_symlink());
    }

    #[test]
    fn a_destination_that_cannot_be_read_as_text_is_an_error() {
        let fixture = Fixture::new(Some(r#"{"theme":"dark"}"#)).existing("{}");
        fs::write(fixture.destination(), [0xff, 0xfe]).expect("bytes");

        assert!(matches!(fixture.merge(true), Err(ProviderError::Io { .. })));
    }
}

#[cfg(test)]
mod toml_merge_tests {
    use super::*;
    use tempfile::TempDir;

    const SOURCE: &str = "host.toml";
    const DESTINATION: &str = "nested/profile.toml";
    const KEYS: &[&str] = &["features", "mcp_servers", "model", "list"];

    struct Fixture {
        home: TempDir,
        profile: TempDir,
    }

    impl Fixture {
        fn new(source: Option<&str>) -> Self {
            let fixture = Self {
                home: TempDir::new().expect("home"),
                profile: TempDir::new().expect("profile"),
            };
            if let Some(source) = source {
                fs::write(fixture.home.path().join(SOURCE), source).expect("source");
            }
            fixture
        }

        fn destination(&self) -> std::path::PathBuf {
            self.profile.path().join(DESTINATION)
        }

        fn existing(self, destination: &str) -> Self {
            let path = self.destination();
            fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            fs::write(path, destination).expect("destination");
            self
        }

        fn merge(&self, create_if_missing: bool) -> Result<(), ProviderError> {
            merge_toml_keys(
                self.profile.path(),
                self.home.path(),
                &TomlKeyMerge {
                    source_rel: SOURCE,
                    dest_rel: DESTINATION,
                    keys: KEYS,
                    create_if_missing,
                },
                ShareBetweenAccounts::all(),
            )
        }

        fn text(&self) -> String {
            fs::read_to_string(self.destination()).expect("destination")
        }

        fn table(&self) -> toml::Table {
            toml::from_str(&self.text()).expect("toml")
        }
    }

    #[test]
    fn merges_nested_tables_recursively_while_preserving_profile_overrides() {
        let fixture = Fixture::new(Some(
            r#"
model = "host-model"
cli_auth_credentials_store = "file"
list = ["host"]

[features]
tui_extensions_statusline = false

[features.code_mode]
direct_only_tool_namespaces = ["mcp__gortex", "gortex"]
enabled = true

[mcp_servers.gortex]
command = "gortex"
startup_timeout_sec = 90

[mcp_servers.alphaxiv]
url = "https://api.alphaxiv.org/mcp/v1"
"#,
        ))
        .existing(
            r#"
model = "profile-model"

[features]
tui_extensions_statusline = true

[features.code_mode]
enabled = false

[mcp_servers.toly_statusline]
command = "toly"

[mcp_servers.gortex]
startup_timeout_sec = 30
"#,
        );

        fixture.merge(false).expect("merge");

        let saved = fixture.table();
        assert_eq!(
            saved.get("model").and_then(toml::Value::as_str),
            Some("profile-model")
        );
        assert!(!saved.contains_key("cli_auth_credentials_store"));
        assert_eq!(
            saved
                .get("list")
                .and_then(toml::Value::as_array)
                .map(Vec::len),
            Some(1)
        );
        let features = saved["features"].as_table().expect("features");
        assert_eq!(features["tui_extensions_statusline"].as_bool(), Some(true));
        let code_mode = features["code_mode"].as_table().expect("code_mode");
        assert_eq!(code_mode["enabled"].as_bool(), Some(false));
        assert!(code_mode.contains_key("direct_only_tool_namespaces"));

        let servers = saved["mcp_servers"].as_table().expect("mcp_servers");
        assert!(servers.contains_key("toly_statusline"));
        assert!(servers.contains_key("alphaxiv"));
        let gortex = servers["gortex"].as_table().expect("gortex");
        assert_eq!(gortex["startup_timeout_sec"].as_integer(), Some(30));
        assert_eq!(gortex["command"].as_str(), Some("gortex"));
    }

    #[test]
    fn unchanged_toml_destination_is_not_rewritten() {
        let mine = "# keep comment\nmodel = \"mine\"\n";
        let fixture = Fixture::new(Some("model = \"host\"\n")).existing(mine);

        fixture.merge(true).expect("merge");

        assert_eq!(fixture.text(), mine);
    }

    #[test]
    fn invalid_source_or_destination_toml_is_ignored() {
        let fixture = Fixture::new(Some("not = = toml"));
        fixture.merge(true).expect("merge");
        assert!(!fixture.destination().exists());

        let invalid_dest = "not = = toml";
        let fixture = Fixture::new(Some("model = \"host\"\n")).existing(invalid_dest);
        fixture.merge(true).expect("merge");
        assert_eq!(fixture.text(), invalid_dest);
    }

    #[cfg(unix)]
    #[test]
    fn linked_toml_destination_is_never_written_through() {
        let fixture = Fixture::new(Some("model = \"host\"\n"));
        let target = fixture.home.path().join("shared.toml");
        fs::write(&target, "other = true\n").expect("target");
        let link = fixture.destination();
        fs::create_dir_all(link.parent().expect("parent")).expect("directory");
        std::os::unix::fs::symlink(&target, &link).expect("link");

        fixture.merge(true).expect("merge");

        assert_eq!(
            fs::read_to_string(&target).expect("target"),
            "other = true\n"
        );
        assert!(link.symlink_metadata().expect("link").is_symlink());
    }
}

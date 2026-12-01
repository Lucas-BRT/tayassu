//! Files a profile starts with, and settings merged into it.

use crate::error::ProviderError;
use crate::isolation::files::write_bytes_atomic;
use crate::isolation::strategy::{JsonKeyMerge, SharedLink};
use std::fs;
use std::path::Path;
use toly_core::RelativeLink;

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

pub(in crate::isolation) fn merge_json_keys(
    state_root: &Path,
    real_home: &Path,
    merge: &JsonKeyMerge,
) -> Result<(), ProviderError> {
    let src_rel = RelativeLink::declared(merge.source_rel);
    let dst_rel = RelativeLink::declared(merge.dest_rel);
    let source_path = real_home.join(src_rel);
    if !source_path.is_file() {
        return Ok(());
    }
    let Ok(raw_source) = fs::read_to_string(&source_path) else {
        return Ok(());
    };
    let Ok(serde_json::Value::Object(source_map)) = serde_json::from_str(&raw_source) else {
        return Ok(());
    };

    let mut extracted = serde_json::Map::new();
    for &key in merge.keys {
        if let Some(val) = source_map.get(key) {
            let non_trivial = match val {
                serde_json::Value::Null => false,
                serde_json::Value::Object(map) => !map.is_empty(),
                serde_json::Value::Array(arr) => !arr.is_empty(),
                _ => true,
            };
            if non_trivial {
                extracted.insert(key.to_owned(), val.clone());
            }
        }
    }
    if extracted.is_empty() {
        return Ok(());
    }

    let dest_path = state_root.join(dst_rel);
    let mut dest_map = match dest_path.symlink_metadata() {
        Ok(meta) if meta.file_type().is_symlink() => return Ok(()),
        Ok(meta) if meta.is_file() => {
            let raw_dest = fs::read_to_string(&dest_path).map_err(|source| ProviderError::Io {
                path: dest_path.clone(),
                source,
            })?;
            let Ok(serde_json::Value::Object(existing)) = serde_json::from_str(&raw_dest) else {
                // Preserve non-object or custom placeholder files without failing profile prep.
                return Ok(());
            };
            existing
        }
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if !merge.create_if_missing {
                return Ok(());
            }
            serde_json::Map::new()
        }
        Err(source) => {
            return Err(ProviderError::Io {
                path: dest_path,
                source,
            });
        }
    };

    let mut changed = false;
    for (key, host_val) in extracted {
        match (dest_map.get_mut(&key), host_val) {
            (Some(serde_json::Value::Object(dst_sub)), serde_json::Value::Object(src_sub)) => {
                for (sub_k, sub_v) in src_sub {
                    if !dst_sub.contains_key(&sub_k) {
                        dst_sub.insert(sub_k, sub_v);
                        changed = true;
                    }
                }
            }
            (None, val) => {
                dest_map.insert(key, val);
                changed = true;
            }
            _ => {}
        }
    }

    if changed {
        let serialized = serde_json::to_vec_pretty(&dest_map).map_err(|err| ProviderError::Io {
            path: dest_path.clone(),
            source: err.into(),
        })?;
        write_bytes_atomic(&dest_path, &serialized)?;
    }

    Ok(())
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
    use serde_json::{Value, json};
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

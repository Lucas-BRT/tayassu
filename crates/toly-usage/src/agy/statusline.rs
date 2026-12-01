//! The status line entry of an `agy` profile.
//!
//! `agy` has no command line option for it, so toly edits the profile's settings and
//! keeps the previous entry to give it back.

use serde_json::{Map, Value, json};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use toly_providers::ProviderError;
use toly_providers::isolation::write_bytes_atomic;

/// Settings file of `agy`, relative to the profile's home.
const SETTINGS_REL: &str = ".gemini/antigravity-cli/settings.json";
/// File in the profile directory holding the entry toly replaced.
const SAVED_FILE: &str = ".toly-statusline.json";
const STATUS_LINE_KEY: &str = "statusLine";
const SAVED_KEY: &str = "previous";

/// The status line of one `agy` profile.
#[derive(Debug, Clone)]
pub struct AgyStatusLine {
    settings: PathBuf,
    saved: PathBuf,
    marker: &'static str,
}

impl AgyStatusLine {
    /// `home` is the profile's home directory and `marker` a text only toly's own
    /// command contains.
    #[must_use]
    pub fn new(profile_dir: &Path, home: &Path, marker: &'static str) -> Self {
        Self {
            settings: home.join(SETTINGS_REL),
            saved: profile_dir.join(SAVED_FILE),
            marker,
        }
    }

    /// Makes `command` the status line, keeping the other options of the user's entry.
    /// Without an enabled one, the built-in status line stays above it.
    ///
    /// Returns `false` when the settings file is a link or not a JSON object, and so is
    /// left alone.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::Io`] if a file cannot be read or written.
    pub fn install(&self, command: &str) -> Result<bool, ProviderError> {
        let Some(mut settings) = self.read_settings()? else {
            return Ok(false);
        };
        let current = settings.get(STATUS_LINE_KEY);
        let previous = if self.is_ours(current) {
            self.saved_entry()
        } else {
            let previous = current.cloned().unwrap_or_default();
            // Saved first, so that the user's entry is never only in memory.
            write_json(&self.saved, &json!({ SAVED_KEY: previous }))?;
            previous
        };
        let mut entry = if let Some(entry) = enabled_command(&previous) {
            entry.clone()
        } else {
            let mut entry = previous.as_object().cloned().unwrap_or_default();
            entry.insert("stack_with_default".to_owned(), json!(true));
            entry
        };
        entry.insert("type".to_owned(), json!("command"));
        entry.insert("command".to_owned(), json!(command));
        entry.insert("enabled".to_owned(), json!(true));
        let entry = Value::Object(entry);
        if current != Some(&entry) {
            settings.insert(STATUS_LINE_KEY.to_owned(), entry);
            write_json(&self.settings, &Value::Object(settings))?;
        }
        Ok(true)
    }

    /// Gives back the entry that [`Self::install`] replaced. An entry changed since
    /// then is the user's, and stays.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::Io`] if a file cannot be read or written.
    pub fn restore(&self) -> Result<(), ProviderError> {
        if !self.saved.exists() {
            return Ok(());
        }
        let Some(mut settings) = self.read_settings()? else {
            return Ok(());
        };
        if self.is_ours(settings.get(STATUS_LINE_KEY)) {
            match self.saved_entry() {
                Value::Null => settings.remove(STATUS_LINE_KEY),
                previous => settings.insert(STATUS_LINE_KEY.to_owned(), previous),
            };
            write_json(&self.settings, &Value::Object(settings))?;
        }
        fs::remove_file(&self.saved).map_err(|source| ProviderError::Io {
            path: self.saved.clone(),
            source,
        })
    }

    /// The command of the user's own enabled status line, if any.
    #[must_use]
    pub fn users_command(&self) -> Option<String> {
        let settings = self.read_settings().ok().flatten()?;
        let current = settings.get(STATUS_LINE_KEY).cloned().unwrap_or_default();
        let entry = if self.is_ours(Some(&current)) {
            self.saved_entry()
        } else {
            current
        };
        let command = enabled_command(&entry)?.get("command")?.as_str()?;
        (!command.contains(self.marker)).then(|| command.to_owned())
    }

    fn is_ours(&self, entry: Option<&Value>) -> bool {
        entry
            .and_then(|entry| entry["command"].as_str())
            .is_some_and(|command| command.contains(self.marker))
    }

    /// The replaced entry; null when there was none.
    fn saved_entry(&self) -> Value {
        fs::read(&self.saved)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map(|saved| saved[SAVED_KEY].clone())
            .unwrap_or_default()
    }

    /// The settings, empty when there is no file; `None` when toly must not touch it.
    fn read_settings(&self) -> Result<Option<Map<String, Value>>, ProviderError> {
        let io_err = |source| ProviderError::Io {
            path: self.settings.clone(),
            source,
        };
        match self.settings.symlink_metadata() {
            Ok(meta) if !meta.is_file() => return Ok(None),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Some(Map::new())),
            Err(error) => return Err(io_err(error)),
        }
        let bytes = fs::read(&self.settings).map_err(io_err)?;
        Ok(serde_json::from_slice(&bytes).ok())
    }
}

/// `entry` when it is a command `agy` would run.
fn enabled_command(entry: &Value) -> Option<&Map<String, Value>> {
    entry.as_object().filter(|entry| {
        entry.get("enabled") != Some(&Value::Bool(false))
            && entry
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|command| !command.trim().is_empty())
    })
}

fn write_json(path: &Path, value: &Value) -> Result<(), ProviderError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| ProviderError::Io {
        path: path.to_path_buf(),
        source: error.into(),
    })?;
    write_bytes_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const MARKER: &str = "__mine";
    const OURS: &str = "toly __mine work";

    struct Profile {
        dir: TempDir,
        line: AgyStatusLine,
    }

    impl Profile {
        fn new(settings: Option<&Value>) -> Self {
            let dir = TempDir::new().expect("temp dir");
            let line = AgyStatusLine::new(dir.path(), &dir.path().join("home"), MARKER);
            if let Some(settings) = settings {
                write_json(&line.settings, settings).expect("settings");
            }
            Self { dir, line }
        }

        fn settings(&self) -> Value {
            serde_json::from_slice(&fs::read(&self.line.settings).expect("read")).expect("json")
        }
    }

    #[test]
    fn the_users_line_keeps_its_options_and_comes_back() {
        let before = json!({"theme": "dark", "statusLine": {"command": "mine.sh", "padding": 1}});
        let profile = Profile::new(Some(&before));

        assert!(profile.line.install(OURS).expect("install"));
        assert!(profile.line.install(OURS).expect("again"));

        let installed = profile.settings();
        assert_eq!(installed["theme"], "dark");
        assert_eq!(
            installed["statusLine"],
            json!({"type": "command", "command": OURS, "padding": 1, "enabled": true})
        );
        assert_eq!(profile.line.users_command().as_deref(), Some("mine.sh"));
        profile.line.restore().expect("restore");
        assert_eq!(profile.settings(), before);
        assert!(!profile.dir.path().join(SAVED_FILE).exists());
    }

    #[test]
    fn without_an_enabled_line_the_built_in_one_stays() {
        for before in [
            json!({}),
            json!({"statusLine": {"command": "off.sh", "enabled": false}}),
        ] {
            let profile = Profile::new(Some(&before));

            assert!(profile.line.install(OURS).expect("install"));

            assert_eq!(profile.settings()["statusLine"]["stack_with_default"], true);
            assert_eq!(profile.line.users_command(), None);
            profile.line.restore().expect("restore");
            assert_eq!(profile.settings(), before);
        }
    }

    #[test]
    fn an_entry_the_user_changed_since_is_theirs() {
        let profile = Profile::new(None);
        assert!(profile.line.install(OURS).expect("install"));
        let changed = json!({"statusLine": {"command": "new.sh"}});
        write_json(&profile.line.settings, &changed).expect("change");

        assert_eq!(profile.line.users_command().as_deref(), Some("new.sh"));
        profile.line.restore().expect("restore");

        assert_eq!(profile.settings(), changed);
    }

    #[cfg(unix)]
    #[test]
    fn links_and_unreadable_settings_are_left_alone() {
        let profile = Profile::new(None);
        fs::create_dir_all(profile.line.settings.parent().expect("parent")).expect("dir");
        fs::write(&profile.line.settings, "{ // comment").expect("write");
        assert!(!profile.line.install(OURS).expect("install"));
        assert_eq!(
            fs::read_to_string(&profile.line.settings).expect("read"),
            "{ // comment"
        );

        let target = profile.dir.path().join("shared.json");
        fs::write(&target, "{}").expect("target");
        fs::remove_file(&profile.line.settings).expect("remove");
        std::os::unix::fs::symlink(&target, &profile.line.settings).expect("link");
        assert!(!profile.line.install(OURS).expect("install"));
        assert_eq!(fs::read_to_string(&target).expect("read"), "{}");
    }
}

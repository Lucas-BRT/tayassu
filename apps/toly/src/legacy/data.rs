//! Data left by `tayassu`, the former name of the application.

use crate::run::session::ActiveSessions;
use anyhow::{Context, Result, bail, ensure};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use toly_store::{
    APP_DIR_NAME, AppConfig, CONFIG_FILE_NAME, LEGACY_APP_DIR_NAME, RuntimeState, STATE_FILE_NAME,
    XdgPaths,
};

/// Variables that point a running process into an account profile.
const PROFILE_VARS: [&str; 4] = ["HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "COPILOT_HOME"];

/// One directory to rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// The `toly` directories and where `tayassu` kept the same data.
pub struct LegacyData {
    config: Option<Move>,
    state: Option<Move>,
    data: Option<Move>,
}

impl LegacyData {
    pub fn of(paths: &XdgPaths) -> Self {
        Self {
            config: Self::counterpart(paths.config_file.parent()),
            state: Self::counterpart(paths.state_file.parent()),
            data: Self::counterpart(paths.profiles_dir.parent()),
        }
    }

    /// The old directory standing next to `dir`. Only the default layout has one: a path
    /// that does not end in `toly` was chosen by someone and is left alone.
    fn counterpart(dir: Option<&Path>) -> Option<Move> {
        let dir = dir.filter(|dir| dir.file_name().is_some_and(|name| name == APP_DIR_NAME))?;
        Some(Move {
            from: dir.with_file_name(LEGACY_APP_DIR_NAME),
            to: dir.to_path_buf(),
        })
    }

    /// Old directories that still hold data. A symlink left by a migration does not count.
    pub fn pending(&self) -> Vec<Move> {
        let mut moves: Vec<Move> = Vec::new();
        for candidate in [&self.config, &self.state, &self.data]
            .into_iter()
            .flatten()
        {
            let is_directory = candidate
                .from
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_dir());
            if is_directory && !moves.contains(candidate) {
                moves.push(candidate.clone());
            }
        }
        moves
    }

    /// Symlinks a migration left at the old paths, each with the directory it points to.
    pub fn links(&self) -> Vec<Move> {
        let mut links: Vec<Move> = Vec::new();
        for candidate in [&self.config, &self.state, &self.data]
            .into_iter()
            .flatten()
        {
            let points_to_new =
                fs::read_link(&candidate.from).is_ok_and(|target| target == candidate.to);
            if points_to_new && !links.contains(candidate) {
                links.push(candidate.clone());
            }
        }
        links
    }

    /// Fails when moving the data would be unsafe. Changes nothing.
    pub fn check(&self, env: impl Fn(&str) -> Option<OsString>) -> Result<()> {
        let pending = self.pending();
        for step in &pending {
            ensure!(
                Self::is_free(&step.to)?,
                "refusing to migrate, nothing was changed: {} already has content; move it away first",
                step.to.display()
            );
        }
        let current_dir = env::current_dir().ok();
        let in_use = PROFILE_VARS
            .iter()
            .filter_map(|name| env(name).map(|value| (*name, PathBuf::from(value))))
            .chain(current_dir.map(|dir| ("the current directory", dir)));
        for (name, path) in in_use {
            ensure!(
                !pending.iter().any(|step| path.starts_with(&step.from)),
                "refusing to migrate, nothing was changed: {name} points inside {}; run `toly migrate` from a normal shell, outside any account session",
                path.display()
            );
        }
        if let Some(state) = self.pending_state_file() {
            Self::refuse_live_sessions(
                RuntimeState::load(&state)
                    .with_context(|| format!("failed to load {}", state.display()))?,
            )?;
        }
        Ok(())
    }

    fn is_free(path: &Path) -> Result<bool> {
        match path.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => {
                Err(error).with_context(|| format!("failed to inspect {}", path.display()))
            }
            Ok(metadata) => Ok(metadata.is_dir()
                && fs::read_dir(path)
                    .with_context(|| format!("failed to read {}", path.display()))?
                    .next()
                    .is_none()),
        }
    }

    fn refuse_live_sessions(mut state: RuntimeState) -> Result<()> {
        let active: Vec<_> = ActiveSessions::in_state(&mut state)
            .iter()
            .map(ToString::to_string)
            .collect();
        ensure!(
            active.is_empty(),
            "refusing to migrate, nothing was changed: {}; close them first",
            active.join("; ")
        );
        Ok(())
    }

    fn pending_file(&self, kind: Option<&Move>, name: &str) -> Option<PathBuf> {
        kind.filter(|step| self.pending().contains(step))
            .map(|step| step.from.join(name))
    }

    fn pending_state_file(&self) -> Option<PathBuf> {
        self.pending_file(self.state.as_ref(), STATE_FILE_NAME)
    }

    /// Moves every pending directory and leaves a symlink at its old path, so that absolute
    /// paths stored by the provider CLIs keep working. Nothing is copied or deleted. If one
    /// step fails, the earlier ones are undone.
    ///
    /// The old configuration and state locks are held, so that an older binary cannot
    /// change either of them or start a session meanwhile.
    pub fn migrate(&self, env: impl Fn(&str) -> Option<OsString>) -> Result<Vec<Move>> {
        self.check(env)?;
        let pending = self.pending();
        let with_state_lock = || match self.pending_state_file() {
            Some(state) => RuntimeState::with_current_locked(&state, |current| {
                Self::refuse_live_sessions(current)?;
                Self::move_all(&pending)
            }),
            None => Self::move_all(&pending),
        };
        match self.pending_file(self.config.as_ref(), CONFIG_FILE_NAME) {
            Some(config) => AppConfig::with_current_locked(&config, |_| with_state_lock()),
            None => with_state_lock(),
        }?;
        Ok(pending)
    }

    fn move_all(steps: &[Move]) -> Result<()> {
        for (done, step) in steps.iter().enumerate() {
            if let Err(error) = Self::move_one(step) {
                for undo in steps[..done].iter().rev() {
                    if let Err(undo_error) = Self::undo(undo) {
                        bail!(
                            "{error:#}; also failed to move {} back to {}: {undo_error:#}",
                            undo.to.display(),
                            undo.from.display()
                        );
                    }
                }
                return Err(error.context("nothing was migrated"));
            }
        }
        Ok(())
    }

    fn move_one(step: &Move) -> Result<()> {
        if step.to.symlink_metadata().is_ok() {
            fs::remove_dir(&step.to)
                .with_context(|| format!("failed to remove empty {}", step.to.display()))?;
        }
        fs::rename(&step.from, &step.to).with_context(|| {
            format!(
                "failed to move {} to {}",
                step.from.display(),
                step.to.display()
            )
        })?;
        if let Err(error) = std::os::unix::fs::symlink(&step.to, &step.from) {
            fs::rename(&step.to, &step.from)
                .with_context(|| format!("failed to move {} back", step.to.display()))?;
            return Err(error).with_context(|| format!("failed to link {}", step.from.display()));
        }
        Ok(())
    }

    fn undo(step: &Move) -> Result<()> {
        fs::remove_file(&step.from)?;
        fs::rename(&step.to, &step.from)?;
        Ok(())
    }
}

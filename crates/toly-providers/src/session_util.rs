//! Shared helpers for reading per-provider session catalogs.

use crate::provider::ProviderSession;
use chrono::{DateTime, Utc};
use std::fs;
use std::path::Path;

/// Maximum characters kept in a normalized session title.
const MAX_TITLE_CHARS: usize = 80;

/// Normalizes whitespace and caps a session title at [`MAX_TITLE_CHARS`].
pub(crate) fn clean_title(raw: &str) -> Option<String> {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut chars = collapsed.chars();
    let truncated: String = chars.by_ref().take(MAX_TITLE_CHARS).collect();
    if chars.next().is_some() {
        Some(format!("{truncated}..."))
    } else {
        Some(truncated)
    }
}

/// Modification timestamp of `path`, falling back to `Utc::UNIX_EPOCH` when unreadable.
pub(crate) fn mtime_utc(path: &Path) -> DateTime<Utc> {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .map_or(DateTime::<Utc>::UNIX_EPOCH, DateTime::<Utc>::from)
}

/// Whether `session_dir` matches `filter` (canonicalized when possible).
///
/// Sessions whose provider does not record a directory (`None`) are kept so they
/// remain discoverable in folder-scoped views.
pub(crate) fn matches_directory(session_dir: Option<&Path>, filter: Option<&Path>) -> bool {
    let Some(target) = filter else {
        return true;
    };
    let Some(actual) = session_dir else {
        return true;
    };
    if actual == target {
        return true;
    }
    match (fs::canonicalize(actual), fs::canonicalize(target)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Sorts sessions newest-first and truncates to `limit`.
pub(crate) fn finalize_sessions(
    mut sessions: Vec<ProviderSession>,
    limit: usize,
) -> Vec<ProviderSession> {
    sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
    sessions.truncate(limit);
    sessions
}

#[cfg(test)]
pub(crate) struct TestCaller;

#[cfg(test)]
impl crate::process::Caller for TestCaller {
    fn cancelled(&self) -> bool {
        false
    }

    fn notice(&self, _message: &str) {}
}

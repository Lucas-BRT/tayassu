//! Linux `/proc` inspection for detecting live provider sessions in an isolated profile.

use crate::isolation::ProfileEnvironment;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use toly_core::{ProviderKind, SessionId};

/// Live process signals observed for one provider inside one isolated profile.
#[derive(Debug, Default)]
pub(crate) struct ProfileActivity {
    /// Session IDs explicitly passed on a live process command line (`--resume`, `--session`, `resume <id>`).
    pub(crate) explicit_ids: HashSet<SessionId>,
    /// Open file descriptor targets inside the profile's `state_root`.
    pub(crate) open_fds: Vec<PathBuf>,
    /// Number of live interactive processes in this profile with no explicit session ID.
    pub(crate) unmatched_interactive: usize,
}

/// Inspects live processes belonging to `provider` inside `profile`.
#[cfg(target_os = "linux")]
pub(crate) fn scan_profile_activity(
    provider: ProviderKind,
    profile: &ProfileEnvironment,
    include_fds: bool,
) -> ProfileActivity {
    let mut activity = ProfileActivity::default();
    let Ok(entries) = fs::read_dir("/proc") else {
        return activity;
    };
    let state_root = profile.state_root();
    let canonical_root = fs::canonicalize(&state_root).unwrap_or(state_root);

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(cmdline_raw) = fs::read(path.join("cmdline")) else {
            continue;
        };
        let args = split_nul_strings(&cmdline_raw);
        if !matches_provider_process(provider, &args) {
            continue;
        }
        let Ok(env_raw) = fs::read(path.join("environ")) else {
            continue;
        };
        if !matches_profile_env(&env_raw, &canonical_root, &profile.profile_dir) {
            continue;
        }

        if let Some(id) = extract_session_id(&args) {
            activity.explicit_ids.insert(id);
        } else {
            activity.unmatched_interactive += 1;
        }

        if include_fds {
            collect_open_fds(&path.join("fd"), &canonical_root, &mut activity.open_fds);
        }
    }

    activity
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn scan_profile_activity(
    _provider: ProviderKind,
    _profile: &ProfileEnvironment,
    _include_fds: bool,
) -> ProfileActivity {
    ProfileActivity::default()
}

fn split_nul_strings(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect()
}

fn exe_basename(arg0: &str) -> &str {
    Path::new(arg0)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(arg0)
}

fn matches_provider_process(provider: ProviderKind, args: &[String]) -> bool {
    let Some(program) = args.first() else {
        return false;
    };
    let base = exe_basename(program);
    match provider {
        ProviderKind::Agy => base == "agy",
        ProviderKind::Claude => base == "claude",
        ProviderKind::Copilot => base == "copilot",
        ProviderKind::Codex => {
            base == "codex"
                && !args
                    .get(1)
                    .is_some_and(|sub| sub == "app-server" || sub == "mcp")
        }
        ProviderKind::Opencode => {
            base == "opencode"
                && !args
                    .get(1)
                    .is_some_and(|sub| sub == "serve" || sub == "session")
        }
    }
}

fn matches_profile_env(env_raw: &[u8], canonical_root: &Path, profile_dir: &Path) -> bool {
    const ENV_KEYS: &[&str] = &[
        "HOME",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "COPILOT_HOME",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
    ];
    for entry in env_raw.split(|&b| b == 0) {
        let text = String::from_utf8_lossy(entry);
        let Some((key, val)) = text.split_once('=') else {
            continue;
        };
        if !ENV_KEYS.contains(&key) || val.is_empty() {
            continue;
        }
        let candidate = Path::new(val);
        if candidate == canonical_root
            || candidate == profile_dir
            || candidate.starts_with(canonical_root)
            || candidate.starts_with(profile_dir)
        {
            return true;
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn collect_open_fds(fd_dir: &Path, canonical_root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(fd_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(target) = fs::read_link(entry.path()) else {
            continue;
        };
        if target.starts_with(canonical_root) {
            out.push(target);
        }
    }
}

/// Extracts an explicit [`SessionId`] from `--resume`, `--session`, `-r`, or `resume <id>`.
fn extract_session_id(args: &[String]) -> Option<SessionId> {
    let mut iter = args.iter().skip(1).peekable();
    while let Some(arg) = iter.next() {
        if let Some(val) = arg
            .strip_prefix("--resume=")
            .or_else(|| arg.strip_prefix("--session="))
        {
            return SessionId::parse(val).ok();
        }
        if matches!(arg.as_str(), "--resume" | "--session" | "-r" | "resume")
            && let Some(next) = iter.peek()
            && !next.starts_with('-')
        {
            return SessionId::parse(next).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_session_id_from_provider_cmdlines() {
        let agy = vec![
            "/usr/bin/agy".to_owned(),
            "--resume".to_owned(),
            "fadf08ab-de3a-4f14-bb6f-dd741dbc1d99".to_owned(),
        ];
        assert_eq!(
            extract_session_id(&agy).as_ref().map(SessionId::as_str),
            Some("fadf08ab-de3a-4f14-bb6f-dd741dbc1d99")
        );

        let codex_last = vec!["codex".to_owned(), "resume".to_owned(), "--last".to_owned()];
        assert_eq!(extract_session_id(&codex_last), None);

        let opencode = vec!["opencode".to_owned(), "--session=ses_123abc".to_owned()];
        assert_eq!(
            extract_session_id(&opencode)
                .as_ref()
                .map(SessionId::as_str),
            Some("ses_123abc")
        );
    }

    #[test]
    fn filters_daemons_for_codex_and_opencode() {
        assert!(!matches_provider_process(
            ProviderKind::Opencode,
            &["opencode".into(), "serve".into(), "--service".into()]
        ));
        assert!(matches_provider_process(
            ProviderKind::Opencode,
            &["/home/u/.opencode/bin/opencode".into()]
        ));
        assert!(!matches_provider_process(
            ProviderKind::Codex,
            &["codex".into(), "app-server".into()]
        ));
        assert!(matches_provider_process(
            ProviderKind::Codex,
            &["/usr/bin/codex".into()]
        ));
    }
}

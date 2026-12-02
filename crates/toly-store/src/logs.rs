//! Lossless disk externalization for sanitized check and tool logs.

use crate::atomic::{create_private_dir_all, write_atomic};
use crate::error::StoreError;
use std::path::{Path, PathBuf};
use toly_core::{SanitizedOutput, sanitize_check_output};

/// Sanitized log output with an optional lossless disk pointer when truncated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalizedLog {
    /// Condensed inline summary (with `[full log: ...]` pointer appended when externalized).
    pub inline_text: String,
    /// Path where the full sanitized log was written, when truncation occurred.
    pub log_path: Option<PathBuf>,
    /// Underlying sanitization details.
    pub sanitized: SanitizedOutput,
}

/// Sanitizes `raw` check output and, when truncated beyond `max_inline_lines`, writes
/// the full ANSI-stripped log atomically under `dir/<label>.log` for lossless retrieval.
///
/// # Errors
/// Returns [`StoreError::Io`] if creating `dir` or writing the externalized log file fails.
pub fn externalize_sanitized_log(
    dir: &Path,
    label: &str,
    raw: &str,
    max_inline_lines: usize,
) -> Result<ExternalizedLog, StoreError> {
    let sanitized = sanitize_check_output(raw, max_inline_lines);
    if !sanitized.truncated {
        return Ok(ExternalizedLog {
            inline_text: sanitized.inline_summary.clone(),
            log_path: None,
            sanitized,
        });
    }

    create_private_dir_all(dir).map_err(|source| StoreError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let safe_label: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let filename = if safe_label.is_empty() {
        "check.log".to_owned()
    } else {
        format!("{safe_label}.log")
    };
    let path = dir.join(filename);
    write_atomic(&path, sanitized.full_sanitized.as_bytes())?;
    let inline_text = format!(
        "{}\n[full log: {} ({} bytes)]",
        sanitized.inline_summary,
        path.display(),
        sanitized.full_sanitized.len()
    );
    Ok(ExternalizedLog {
        inline_text,
        log_path: Some(path),
        sanitized,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    #[test]
    fn externalizes_only_when_truncated() {
        let dir = tempfile::tempdir().expect("tempdir");
        let small =
            externalize_sanitized_log(dir.path(), "unit", "PASS ok\n", 10).expect("small log");
        assert!(small.log_path.is_none());

        let mut big_raw = String::new();
        for i in 0..25 {
            let _ = writeln!(big_raw, "PASS test_{i}");
        }
        big_raw.push_str("error: failed assertion\n");

        let big =
            externalize_sanitized_log(dir.path(), "unit check", &big_raw, 5).expect("big log");
        let path = big.log_path.expect("log path");
        assert!(path.exists());
        assert!(big.inline_text.contains("[full log:"));
        let on_disk = std::fs::read_to_string(&path).expect("read");
        assert!(on_disk.contains("PASS test_0"));
        assert!(on_disk.contains("error: failed assertion"));
    }
}

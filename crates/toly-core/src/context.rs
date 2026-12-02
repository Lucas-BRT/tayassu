//! Cache-aware prompt zoning (`CAPC`) and ingestion-aware output sanitization (`TokenPilot`).

use std::fmt::Write as _;

/// Default maximum lines kept inline before externalizing full logs to disk.
pub const DEFAULT_MAX_INLINE_LOG_LINES: usize = 40;

/// Three-zone prompt builder preserving prefix-cache stability (`STATIC` -> `QUASI` -> `DYNAMIC`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptZones {
    /// Immutable rules, invariants, and task contract placed at byte zero.
    pub static_prefix: Vec<String>,
    /// Semi-stable workspace and stage context placed after [`Self::static_prefix`].
    pub quasi_static: Vec<String>,
    /// Per-turn volatile deltas, errors, and timestamps placed strictly at the tail.
    pub dynamic_tail: Vec<String>,
}

impl PromptZones {
    /// Renders zones in strict `STATIC` -> `QUASI` -> `DYNAMIC` order so volatile edits
    /// never invalidate earlier cached prefixes.
    #[must_use]
    pub fn render(&self) -> String {
        let mut sections = Vec::new();
        for block in self
            .static_prefix
            .iter()
            .chain(&self.quasi_static)
            .chain(&self.dynamic_tail)
        {
            let trimmed = block.trim();
            if !trimmed.is_empty() {
                sections.push(trimmed);
            }
        }
        sections.join("\n\n")
    }
}

/// Result of stripping ANSI codes and condensing noisy check output for context hygiene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedOutput {
    /// Condensed output suitable for inline prompt injection.
    pub inline_summary: String,
    /// Full ANSI-stripped text suitable for lossless disk storage.
    pub full_sanitized: String,
    /// True when lines were omitted from [`Self::inline_summary`].
    pub truncated: bool,
    /// Number of ANSI escape bytes removed.
    pub stripped_bytes: usize,
}

/// Strips ANSI escape sequences from `raw` and condenses long logs to fit `max_inline_lines`
/// while preserving error/failure lines and the trailing summary.
#[must_use]
pub fn sanitize_check_output(raw: &str, max_inline_lines: usize) -> SanitizedOutput {
    let (cleaned, stripped_bytes) = strip_ansi(raw);
    let lines: Vec<&str> = cleaned.lines().collect();
    if max_inline_lines == 0 || lines.len() <= max_inline_lines {
        return SanitizedOutput {
            inline_summary: cleaned.clone(),
            full_sanitized: cleaned,
            truncated: false,
            stripped_bytes,
        };
    }

    let mut kept = Vec::new();
    let tail_keep = (max_inline_lines / 2).max(1);
    let tail_start = lines.len().saturating_sub(tail_keep);

    for (idx, &line) in lines.iter().enumerate() {
        if idx >= tail_start || is_diagnostic_line(line) {
            kept.push(line);
        }
    }
    if kept.len() > max_inline_lines {
        let excess = kept.len() - max_inline_lines;
        kept.drain(0..excess);
    }

    let omitted = lines.len().saturating_sub(kept.len());
    let mut inline_summary = String::new();
    if omitted > 0 {
        let _ = writeln!(
            inline_summary,
            "[... {omitted} noisy/passing lines omitted ...]"
        );
    }
    inline_summary.push_str(&kept.join("\n"));

    SanitizedOutput {
        inline_summary,
        full_sanitized: cleaned,
        truncated: omitted > 0,
        stripped_bytes,
    }
}

fn is_diagnostic_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("error")
        || lower.contains("fail")
        || lower.contains("panic")
        || lower.contains("warning:")
        || lower.contains("thread '")
}

fn strip_ansi(input: &str) -> (String, usize) {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.char_indices().peekable();
    let mut stripped = 0usize;

    while let Some((idx, ch)) = chars.next() {
        if ch == '\x1b' {
            let start = idx;
            if let Some(&(_, '[')) = chars.peek() {
                chars.next();
                for (_, next_ch) in chars.by_ref() {
                    if ('@'..='~').contains(&next_ch) {
                        break;
                    }
                }
            }
            let end = chars.peek().map_or(input.len(), |(pos, _)| *pos);
            stripped = stripped.saturating_add(end.saturating_sub(start));
        } else {
            out.push(ch);
        }
    }

    (out, stripped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_zones_preserve_prefix_when_dynamic_changes() {
        let base = PromptZones {
            static_prefix: vec!["RULE: keep invariants".to_owned()],
            quasi_static: vec!["REPO: toly".to_owned()],
            dynamic_tail: vec!["TURN 1: check failed".to_owned()],
        };
        let next = PromptZones {
            dynamic_tail: vec!["TURN 2: retry passed".to_owned()],
            ..base.clone()
        };
        let r1 = base.render();
        let r2 = next.render();
        let shared = "RULE: keep invariants\n\nREPO: toly\n\n";
        assert!(r1.starts_with(shared), "{r1}");
        assert!(r2.starts_with(shared), "{r2}");
    }

    #[test]
    fn sanitize_check_output_strips_ansi_and_keeps_errors() {
        let mut raw = String::from("\x1b[32mPASS\x1b[0m unit_a\n");
        for i in 0..30 {
            let _ = writeln!(raw, "PASS test_{i}");
        }
        raw.push_str("\x1b[31merror[E0308]: mismatched types\x1b[0m\n");
        raw.push_str("summary: 1 failed\n");

        let sanitized = sanitize_check_output(&raw, 10);
        assert!(sanitized.truncated);
        assert!(sanitized.stripped_bytes > 0);
        assert!(!sanitized.inline_summary.contains('\x1b'));
        assert!(sanitized.inline_summary.contains("error[E0308]"));
        assert!(sanitized.inline_summary.contains("summary: 1 failed"));
        assert!(sanitized.full_sanitized.contains("PASS test_0"));
    }
}

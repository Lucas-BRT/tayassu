//! Reading the text a status command prints, shared by the providers that print it.

/// Substring marker emitted by `agy` when a profile has no stored OAuth credentials.
pub(crate) const AUTH_REQUIRED_MARKER: &str = "authentication required";

pub(crate) fn slugify(raw: &str) -> String {
    let mut result = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            result.push(ch);
            prev_dash = false;
        } else if !prev_dash && !result.is_empty() {
            result.push('-');
            prev_dash = true;
        }
    }
    result.trim_end_matches('-').to_owned()
}

/// Splits a whitespace-aligned table row on runs of two or more ASCII spaces.
pub(crate) fn split_table_columns(line: &str) -> Vec<&str> {
    if line.contains('\t') {
        return line
            .split('\t')
            .map(str::trim)
            .filter(|segment| !segment.is_empty())
            .collect();
    }

    let mut columns = Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0;
    let mut idx = 0;

    while idx < bytes.len() {
        if bytes[idx] == b' ' && idx + 1 < bytes.len() && bytes[idx + 1] == b' ' {
            let segment = line[start..idx].trim();
            if !segment.is_empty() {
                columns.push(segment);
            }
            while idx < bytes.len() && bytes[idx] == b' ' {
                idx += 1;
            }
            start = idx;
        } else {
            idx += 1;
        }
    }

    let tail = line[start..].trim();
    if !tail.is_empty() {
        columns.push(tail);
    }
    columns
}

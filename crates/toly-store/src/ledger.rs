//! Append-only monthly JSONL telemetry ledger (`telemetry-ledger/YYYY-MM.jsonl`).
//!
//! Keeps durable, untruncated empirical records (`SessionSnapshot`, `QuotaBurn`, and
//! `CompactionEvent`) stamped with binary/harness provenance and exact UTC timestamps so
//! long-term calibration and offline analysis never lose history to `telemetry.json` ring caps.

use crate::atomic::create_private_dir_all;
use crate::error::StoreError;
use crate::telemetry::{CompactionEventRecord, RecordedSessionTelemetry};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use toly_core::{
    AccountId, ProviderKind, QuotaBurnSample, StaticContextOverhead, TelemetryProvenance,
};

/// Subdirectory sibling to `telemetry.json` storing monthly append-only JSONL ledger files.
pub const TELEMETRY_LEDGER_DIR_NAME: &str = "telemetry-ledger";

/// File extension used for monthly ledger files.
const LEDGER_FILE_EXTENSION: &str = "jsonl";

/// Unix file mode (`0600`) for private telemetry ledger files.
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

/// Single append-only record written to a monthly `YYYY-MM.jsonl` telemetry ledger file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LedgerEntry {
    /// Updated session summary snapshot captured after new turns or a parser upgrade.
    SessionSnapshot {
        provenance: TelemetryProvenance,
        session: RecordedSessionTelemetry,
    },
    /// Paired quota-window burn and token delta observed for one account.
    QuotaBurn(QuotaBurnSample),
    /// BRT / autocompact evaluation or compaction trigger event.
    CompactionEvent {
        provenance: TelemetryProvenance,
        event: CompactionEventRecord,
    },
    /// Static profile prompt-overhead snapshot (rules, MCP schemas, skill catalog).
    OverheadSnapshot {
        provenance: TelemetryProvenance,
        account_id: AccountId,
        provider: ProviderKind,
        overhead: StaticContextOverhead,
    },
}

impl LedgerEntry {
    /// Returns the primary UTC timestamp used to route this entry into its `YYYY-MM.jsonl` file.
    #[must_use]
    pub const fn timestamp(&self) -> DateTime<Utc> {
        match self {
            Self::SessionSnapshot { provenance, .. }
            | Self::OverheadSnapshot { provenance, .. } => provenance.captured_at,
            Self::QuotaBurn(sample) => sample.timestamp_end,
            Self::CompactionEvent { event, .. } => event.timestamp,
        }
    }
}

/// Handle to the append-only monthly telemetry ledger directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryLedger {
    dir: PathBuf,
}

impl TelemetryLedger {
    /// Resolves the sibling `telemetry-ledger/` directory next to `telemetry.json`.
    #[must_use]
    pub fn for_telemetry_file(telemetry_file: &Path) -> Self {
        let dir = telemetry_file
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(TELEMETRY_LEDGER_DIR_NAME);
        Self { dir }
    }

    /// Creates a ledger rooted at an explicit directory.
    #[must_use]
    pub const fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Path to the ledger directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Path to the monthly JSONL file for `year_month` (e.g. `"2026-12"`).
    #[must_use]
    pub fn month_file(&self, year_month: &str) -> PathBuf {
        self.dir
            .join(format!("{year_month}.{LEDGER_FILE_EXTENSION}"))
    }

    /// Appends `entries` as newline-delimited JSON routed by each entry's UTC `YYYY-MM`.
    ///
    /// # Errors
    /// Returns [`StoreError::Io`] or [`StoreError::StateSerialize`] if directory creation,
    /// serialization, or file append fails.
    pub fn append_entries(&self, entries: &[LedgerEntry]) -> Result<(), StoreError> {
        if entries.is_empty() {
            return Ok(());
        }
        create_private_dir_all(&self.dir).map_err(|source| StoreError::Io {
            path: self.dir.clone(),
            source,
        })?;

        let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for entry in entries {
            let month = entry.timestamp().format("%Y-%m").to_string();
            let line = serde_json::to_string(entry)?;
            grouped.entry(month).or_default().push(line);
        }

        for (month, lines) in grouped {
            let path = self.month_file(&month);
            let mut file = open_append_private(&path)?;
            let mut payload = String::new();
            for line in lines {
                payload.push_str(&line);
                payload.push('\n');
            }
            file.write_all(payload.as_bytes())
                .map_err(|source| StoreError::Io {
                    path: path.clone(),
                    source,
                })?;
        }
        Ok(())
    }

    /// Reads all valid entries from one monthly file (`YYYY-MM`), returning empty if absent.
    ///
    /// Malformed or truncated lines are skipped so a crash mid-append never blocks reads.
    ///
    /// # Errors
    /// Returns [`StoreError::Io`] if the file exists but cannot be opened.
    pub fn read_month(&self, year_month: &str) -> Result<Vec<LedgerEntry>, StoreError> {
        let path = self.month_file(year_month);
        if !path.is_file() {
            return Ok(Vec::new());
        }
        read_jsonl_file(&path)
    }

    /// Reads all valid entries across all monthly ledger files in chronological filename order.
    ///
    /// # Errors
    /// Returns [`StoreError::Io`] if the directory exists but cannot be read.
    pub fn read_all(&self) -> Result<Vec<LedgerEntry>, StoreError> {
        if !self.dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut files: Vec<PathBuf> = Vec::new();
        let entries = fs::read_dir(&self.dir).map_err(|source| StoreError::Io {
            path: self.dir.clone(),
            source,
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path.extension().and_then(|ext| ext.to_str()) == Some(LEDGER_FILE_EXTENSION)
            {
                files.push(path);
            }
        }
        files.sort();
        let mut all = Vec::new();
        for file in files {
            all.extend(read_jsonl_file(&file)?);
        }
        Ok(all)
    }
}

fn open_append_private(path: &Path) -> Result<fs::File, StoreError> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(PRIVATE_FILE_MODE);
    }
    opts.open(path).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn read_jsonl_file(path: &Path) -> Result<Vec<LedgerEntry>, StoreError> {
    let file = fs::File::open(path).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<LedgerEntry>(trimmed) {
            out.push(entry);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tempfile::TempDir;
    use toly_core::{
        AccountId, CURRENT_PARSER_REVISION, ContextBandTokens, ModelBucket, PlanKind, ProviderKind,
        TokenUsage,
    };

    #[test]
    fn ledger_routes_entries_by_month_and_skips_corrupted_lines() {
        let dir = TempDir::new().expect("tempdir");
        let ledger = TelemetryLedger::for_telemetry_file(&dir.path().join("telemetry.json"));
        let dec = Utc.with_ymd_and_hms(2026, 12, 4, 12, 0, 0).unwrap();
        let nov = Utc.with_ymd_and_hms(2026, 11, 28, 10, 0, 0).unwrap();
        let account: AccountId = "claude-main".parse().expect("account");

        let make_sample = |ts: DateTime<Utc>, delta: u8| {
            LedgerEntry::QuotaBurn(QuotaBurnSample {
                provenance: TelemetryProvenance {
                    toly_version: "0.7.0".to_owned(),
                    harness_version: Some("2.1.332".to_owned()),
                    parser_revision: CURRENT_PARSER_REVISION,
                    machine_id: TelemetryProvenance::machine_fingerprint("host-a"),
                    plan_kind: PlanKind::Subscription,
                    captured_at: ts,
                },
                timestamp_start: ts,
                timestamp_end: ts,
                account_id: account.clone(),
                provider: ProviderKind::Claude,
                model: Some("claude-sonnet-5-5".to_owned()),
                window_name: "5h".to_owned(),
                bucket: ModelBucket::default_bucket(),
                window_resets_at: None,
                quota_before_pct: 90,
                quota_after_pct: 90 - delta,
                quota_delta_pct: delta,
                tokens_delta: TokenUsage {
                    cache_read: 500_000,
                    output: 2_000,
                    ..TokenUsage::default()
                },
                turns_delta: 4,
                context_bands: ContextBandTokens::default(),
                peak_context_tokens: 150_000,
                cold_miss_turns: 0,
                spontaneous_eviction_turns: 0,
                compactions_in_interval: 0,
                reported_cost_usd_delta: None,
            })
        };

        ledger
            .append_entries(&[make_sample(nov, 3), make_sample(dec, 5)])
            .expect("append");
        assert!(ledger.month_file("2026-11").is_file());
        assert!(ledger.month_file("2026-12").is_file());

        // Inject one truncated line into 2026-12 and ensure reading skips it cleanly.
        let mut f = open_append_private(&ledger.month_file("2026-12")).expect("open");
        writeln!(f, "{{\"kind\":\"quota-burn\",\"broken\":").expect("write broken");

        assert_eq!(ledger.read_month("2026-11").expect("nov").len(), 1);
        assert_eq!(ledger.read_month("2026-12").expect("dec").len(), 1);
        assert_eq!(ledger.read_all().expect("all").len(), 2);
    }
}

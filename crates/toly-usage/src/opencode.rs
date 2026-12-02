pub(crate) mod statusline;

use crate::text::{slugify, split_table_columns};
use crate::{ProbeCommand, ProbeOutput, QuotaSource, StructuredReading, UsageError};
use std::collections::BTreeSet;

use crate::rpc;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use toly_core::{
    AccountConfig, AccountId, KeyBudget, MAX_REMAINING_PERCENT, ModelBucket, ProviderKind,
    QuotaWindow, RemainingPercent,
};
use toly_providers::process::{Caller, account_executable, run_bounded_output};
use toly_providers::{AdapterRegistry, ProfileEnvironment};
use toly_store::XdgPaths;

/// Deadline for each CLI or HTTP query.
const TIMEOUT: Duration = Duration::from_secs(8);
/// Maximum accepted catalog, credential export or usage response size.
const RESPONSE_LIMIT: u64 = 4 * 1024 * 1024;
const COPILOT: &str = "github-copilot";
const OPENROUTER: &str = "openrouter";
const GO: &str = "opencode-go";
const OPENROUTER_FREE: &str = "openrouter-free";

/// Per-account mutexes preventing concurrent Copilot quota-server spawns when a Copilot account
/// is probed directly and via `opencode_copilot_account` in the same parallel probe batch.
pub(crate) fn copilot_probe_mutex(account_id: &AccountId) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<BTreeMap<AccountId, Arc<Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut guard = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(
        guard
            .entry(account_id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

/// What an unreadable list of connections is reported as.
const INVALID_CONNECTIONS: &str = "invalid OpenCode connection list";

pub(crate) fn probe(
    account: &AccountConfig,
    executable: &Path,
    profile: &ProfileEnvironment,
    configured_accounts: &[AccountConfig],
    paths: &XdgPaths,
    caller: &dyn Caller,
) -> Result<ProbeOutput, UsageError> {
    let auth = opencode_output(
        executable,
        profile,
        &["auth", "list", "--format", "json"],
        caller,
    )?;
    let auth: Value = serde_json::from_slice(&auth).map_err(|source| UsageError::InvalidJson {
        what: INVALID_CONNECTIONS,
        source,
    })?;
    let integrations = auth
        .as_array()
        .ok_or_else(|| UsageError::unusable(INVALID_CONNECTIONS))?;
    let models = opencode_output(executable, profile, &["models"], caller)?;
    let models = String::from_utf8(models).map_err(UsageError::CatalogEncoding)?;
    let mut result = ProbeOutput::default();
    for raw in models.lines().map(str::trim) {
        let Some((integration, model)) = raw.split_once('/') else {
            continue;
        };
        if integration.is_empty() || model.is_empty() || integration.contains(':') {
            continue;
        }
        if let Ok(parsed_model) = raw.parse::<ModelBucket>()
            && parsed_model.as_str() == raw
        {
            let scope = if integration == OPENROUTER && parsed_model.is_free_variant() {
                OPENROUTER_FREE
            } else {
                integration
            };
            if let Ok(bucket) = scope.parse::<ModelBucket>() {
                result.model_buckets.insert(parsed_model, bucket);
            }
        }
    }

    for integration in integrations {
        let (Some(id), Some(connections)) = (
            integration["id"].as_str(),
            integration["connections"].as_array(),
        ) else {
            continue;
        };
        if connections.is_empty() {
            continue;
        }
        let Ok(bucket) = id.parse::<ModelBucket>() else {
            continue;
        };
        result.windows.push(QuotaWindow {
            window_name: "auth".to_owned(),
            bucket,
            remaining: None,
            resets_at: None,
        });

        let adapter_result = match id {
            COPILOT if connections.len() == 1 => {
                linked_copilot(account, configured_accounts, paths, caller)
                    .map(|windows| result.windows.extend(windows))
            }
            GO | OPENROUTER => api_key_usage(id, executable, profile, &mut result, caller),
            _ => Ok(()),
        };
        if let Err(error) = adapter_result {
            if error.is_interrupted() {
                return Err(error);
            }
            tracing::debug!(account = %account.id, integration = id, %error, "OpenCode quota unavailable");
        }
    }
    Ok(result)
}

fn linked_copilot(
    account: &AccountConfig,
    configured_accounts: &[AccountConfig],
    paths: &XdgPaths,
    caller: &dyn Caller,
) -> Result<Vec<QuotaWindow>, UsageError> {
    let Some(link) = &account.opencode_copilot_account else {
        return Ok(Vec::new());
    };
    let linked = configured_accounts
        .iter()
        .find(|item| &item.id == link && item.provider == ProviderKind::Copilot)
        .ok_or_else(|| UsageError::unusable("linked Copilot profile missing"))?;
    let lock = copilot_probe_mutex(&linked.id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let executable = account_executable(linked, &paths.home_dir);
    let profile = AdapterRegistry
        .adapter_for(ProviderKind::Copilot)
        .build_environment(linked, &paths.profiles_dir);
    let notices = profile.prepare(&paths.home_dir)?;
    for message in &notices {
        caller.notice(message);
    }
    let mut command = Command::new(executable);
    profile.apply_to_command(&mut command);
    let snapshot = rpc::read_quota(command, crate::QuotaServer::CopilotServer, caller)?;
    let mut windows = crate::parse_quota_snapshot(ProviderKind::Copilot, &snapshot)?.windows;
    let bucket: ModelBucket = COPILOT.parse()?;
    for window in &mut windows {
        window.bucket = bucket.clone();
    }
    Ok(windows)
}

fn api_key_usage(
    id: &str,
    executable: &Path,
    profile: &ProfileEnvironment,
    result: &mut ProbeOutput,
    caller: &dyn Caller,
) -> Result<(), UsageError> {
    let export = opencode_output(executable, profile, &["auth", "export", id], caller)?;
    // The causes of these errors are dropped: they could quote a credential.
    let export: Value = serde_json::from_slice(&export)
        .map_err(|_| UsageError::unusable("invalid OpenCode credential export"))?;
    let key = active_key(&export, id)
        .ok_or_else(|| UsageError::unusable("OpenCode did not export an active API key"))?;
    let endpoint = if id == GO {
        "https://opencode.ai/inference/go/v1/usage"
    } else {
        "https://openrouter.ai/api/v1/key"
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .build()
        .into();
    let snapshot = agent
        .get(endpoint)
        .header("Authorization", &format!("Bearer {key}"))
        .call()
        .map_err(|_| UsageError::unusable("integration usage request failed"))?
        .body_mut()
        .with_config()
        .limit(RESPONSE_LIMIT)
        .read_json::<Value>()
        .map_err(|_| UsageError::unusable("invalid integration usage response"))?;
    if id == GO {
        result.windows.extend(go_windows(&snapshot)?);
    } else {
        read_openrouter(&snapshot, result)?;
    }
    Ok(())
}

fn active_key<'a>(export: &'a Value, integration: &str) -> Option<&'a str> {
    export
        .as_array()?
        .iter()
        .filter(|entry| {
            entry["active"].as_bool() == Some(true)
                && entry["integrationID"].as_str() == Some(integration)
        })
        .find_map(|entry| entry["value"]["key"].as_str().filter(|key| !key.is_empty()))
}

fn go_windows(snapshot: &Value) -> Result<Vec<QuotaWindow>, UsageError> {
    let usage = snapshot["usage"]
        .as_object()
        .ok_or_else(|| UsageError::unusable("OpenCode Go usage missing"))?;
    let bucket: ModelBucket = GO.parse()?;
    ["rolling", "weekly", "monthly"]
        .into_iter()
        .filter_map(|name| usage.get(name).map(|meter| (name, meter)))
        .map(|(name, meter)| {
            let used = meter["percent"]
                .as_u64()
                .and_then(|value| u8::try_from(value).ok())
                .filter(|value| *value <= MAX_REMAINING_PERCENT)
                .ok_or_else(|| UsageError::unusable("invalid Go quota percentage"))?;
            let resets_at = meter["resetsAt"]
                .as_str()
                .ok_or_else(|| UsageError::unusable("Go quota reset missing"))?
                .parse::<DateTime<Utc>>()?;
            let remaining = if meter["status"] == "rate-limited" {
                0
            } else {
                MAX_REMAINING_PERCENT - used
            };
            Ok(QuotaWindow {
                window_name: name.to_owned(),
                bucket: bucket.clone(),
                remaining: Some(RemainingPercent::try_from(remaining)?),
                resets_at: Some(resets_at),
            })
        })
        .collect()
}

fn read_openrouter(snapshot: &Value, result: &mut ProbeOutput) -> Result<(), UsageError> {
    let data = &snapshot["data"];
    let key_budget = data["limit_remaining"]
        .as_f64()
        .map(|amount| (amount, data["limit_reset"].as_str()));
    let effective = &data["effective_budget"];
    let workspace_budget = effective["remaining_usd"]
        .as_f64()
        .map(|amount| (amount, effective["reset_interval"].as_str()));
    if let Some((amount, reset)) = key_budget
        .into_iter()
        .chain(workspace_budget)
        .min_by(|a, b| a.0.total_cmp(&b.0))
    {
        result.key_budget = Some(KeyBudget {
            remaining_usd: format!("{amount:.2}"),
            reset_interval: reset.map(str::to_owned),
        });
    }
    let free = &data["free_model_daily_requests"];
    if let (Some(remaining), Some(limit)) = (free["remaining"].as_u64(), free["limit"].as_u64())
        && limit > 0
        && remaining <= limit
    {
        let percent =
            (u128::from(remaining) * u128::from(MAX_REMAINING_PERCENT)).div_ceil(u128::from(limit));
        let resets_at = free["resets_at"]
            .as_str()
            .or_else(|| free["resetsAt"].as_str())
            .and_then(|raw| raw.parse::<DateTime<Utc>>().ok())
            .or_else(|| {
                Utc::now()
                    .date_naive()
                    .succ_opt()
                    .map(|date| date.and_time(chrono::NaiveTime::MIN).and_utc())
            });
        result.windows.push(QuotaWindow {
            window_name: "free-requests-daily".to_owned(),
            bucket: OPENROUTER_FREE.parse()?,
            remaining: Some(RemainingPercent::try_from(u8::try_from(percent)?)?),
            resets_at,
        });
    }
    Ok(())
}

fn opencode_output(
    executable: &Path,
    profile: &ProfileEnvironment,
    args: &[&str],
    caller: &dyn Caller,
) -> Result<Vec<u8>, UsageError> {
    let mut cmd = Command::new(executable);
    cmd.args(args);
    profile.apply_to_command(&mut cmd);
    let output = run_bounded_output(&mut cmd, TIMEOUT, RESPONSE_LIMIT, "OpenCode", caller)?;
    if !output.status.success() {
        return Err(UsageError::unusable(format!(
            "OpenCode command failed with {}",
            output.status
        )));
    }
    Ok(output.stdout)
}

/// Reads the quota behind the integrations of an `OpenCode` account.
#[derive(Debug, Default, Clone, Copy)]
pub struct OpencodeUsage;

impl QuotaSource for OpencodeUsage {
    fn structured_reading(&self) -> Option<StructuredReading> {
        Some(StructuredReading::ModelCatalog)
    }

    fn failed_status_may_ask_for_login(&self) -> bool {
        false
    }

    fn probe_command(&self) -> Option<ProbeCommand> {
        Some(ProbeCommand {
            args: vec!["auth".to_owned(), "list".to_owned()],
        })
    }

    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        _now: DateTime<Utc>,
    ) -> Result<ProbeOutput, UsageError> {
        let mut windows = Vec::new();
        let mut seen_buckets = BTreeSet::new();

        for line in raw_output.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let columns = split_table_columns(trimmed);
            let is_stored = columns
                .last()
                .is_some_and(|col| col.eq_ignore_ascii_case("stored"));
            if !is_stored {
                continue;
            }
            let raw_provider = columns[0];
            let slug = slugify(raw_provider);
            if let Ok(bucket) = slug.parse::<ModelBucket>()
                && seen_buckets.insert(bucket.clone())
            {
                windows.push(QuotaWindow {
                    window_name: "auth".to_owned(),
                    bucket,
                    remaining: None,
                    resets_at: None,
                });
            }
        }

        if windows.is_empty() {
            return Err(UsageError::AuthenticationRequired {
                provider: ProviderKind::Opencode,
                account_id: account.id.clone(),
            });
        }

        Ok(ProbeOutput {
            windows,
            ..ProbeOutput::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn takes_first_active_key_for_the_exact_integration() {
        let export = json!([
            {"integrationID": "openrouter", "active": false, "value": {"key": "old"}},
            {"integrationID": "opencode-go", "active": true, "value": {"key": "different"}},
            {"integrationID": "openrouter", "active": true, "value": {"key": "valid"}},
            {"integrationID": "openrouter", "active": true, "value": {"key": "secondary"}}
        ]);
        assert_eq!(active_key(&export, "openrouter"), Some("valid"));
        assert_eq!(active_key(&export, "google"), None);
    }

    #[test]
    fn keeps_openrouter_budget_separate_from_free_request_quota() {
        let mut result = ProbeOutput::default();
        read_openrouter(
            &json!({"data": {
                "limit_remaining": 20,
                "limit_reset": "monthly",
                "effective_budget": {"remaining_usd": 7.5, "reset_interval": "weekly"},
                "free_model_daily_requests": {"remaining": 1, "limit": 1000}
            }}),
            &mut result,
        )
        .expect("parse OpenRouter key response");
        assert_eq!(
            result.key_budget,
            Some(KeyBudget {
                remaining_usd: "7.50".to_owned(),
                reset_interval: Some("weekly".to_owned()),
            })
        );
        assert_eq!(result.windows.len(), 1);
        assert_eq!(result.windows[0].bucket.as_str(), OPENROUTER_FREE);
        assert_eq!(
            result.windows[0].remaining.map(RemainingPercent::value),
            Some(1)
        );
    }
}

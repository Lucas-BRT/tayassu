//! How the quota of a Copilot account is read.

use crate::{ProbeOutput, QuotaServer, QuotaSource, StructuredReading, UsageError};
use chrono::{DateTime, Utc};
use toly_core::{AccountConfig, ProviderKind};
use toly_providers::ProfileEnvironment;

/// Reads the quota of a Copilot account.
#[derive(Debug, Default, Clone, Copy)]
pub struct CopilotUsage;

/// Credential/config filenames written under `COPILOT_HOME` after `copilot login`.
const COPILOT_CREDENTIAL_FILES: &[&str] = &["config.json", "hosts.json"];

impl QuotaSource for CopilotUsage {
    fn structured_reading(&self) -> Option<StructuredReading> {
        Some(StructuredReading::QuotaServer(QuotaServer::CopilotServer))
    }

    fn probes_one_at_a_time(&self) -> bool {
        true
    }

    fn probe_local(
        &self,
        account: &AccountConfig,
        env_profile: &ProfileEnvironment,
        _now: DateTime<Utc>,
    ) -> Option<Result<ProbeOutput, UsageError>> {
        let has_profile_cred = COPILOT_CREDENTIAL_FILES
            .iter()
            .any(|name| env_profile.profile_dir.join(name).is_file());

        if has_profile_cred {
            Some(Err(UsageError::AuthenticationUnverified {
                account_id: account.id.clone(),
            }))
        } else {
            Some(Err(UsageError::AuthenticationRequired {
                provider: ProviderKind::Copilot,
                account_id: account.id.clone(),
            }))
        }
    }

    fn parse_usage_output(
        &self,
        _account: &AccountConfig,
        _raw_output: &str,
        _now: DateTime<Utc>,
    ) -> Result<ProbeOutput, UsageError> {
        // There is no status command: the local reading always answers.
        Err(UsageError::ProbeNotImplemented {
            provider: ProviderKind::Copilot,
        })
    }
}

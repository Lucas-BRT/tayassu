//! Asking before a run goes on at the user's cost.

use crate::run::question;
use anyhow::Result;
use chrono::Utc;
use toly_core::{AccountId, MetricReading, PaidUsageOffer, format_countdown};

/// The paid usage of one account, about to be asked about.
#[derive(Debug, Clone)]
pub(crate) struct PaidQuestion {
    pub(crate) account: AccountId,
    pub(crate) offer: PaidUsageOffer,
}

impl PaidQuestion {
    fn text(&self) -> String {
        let reset = self.offer.resets_at.map_or_else(String::new, |reset| {
            format!(" (back in {})", format_countdown(reset - Utc::now()))
        });
        format!(
            "toly: the plan limit of '{}' is used up{reset}.\n\
             toly: it can go on with paid usage, which costs money. At the last probe, \
             {}. toly cannot cap what the session spends.\n\
             toly: use paid usage? Type y and press Enter [y/N] ",
            self.account,
            reserve_summary(&self.offer.reading)
        )
    }

    /// Asks on the terminal. Without one the answer is no.
    ///
    /// # Errors
    ///
    /// Returns an error if the terminal cannot be read or written.
    pub(crate) fn ask(&self) -> Result<bool> {
        question::ask(&self.text())
    }
}

/// What the reserve read, as the middle of a sentence.
fn reserve_summary(reading: &MetricReading) -> String {
    match reading {
        MetricReading::Spend { used, limit } => {
            let limit = limit
                .as_ref()
                .map_or_else(String::new, |limit| format!(" of {limit}"));
            format!("{used}{limit} was spent this month")
        }
        MetricReading::Credits {
            unlimited: true, ..
        } => "its credits had no limit".to_owned(),
        MetricReading::Credits {
            balance: Some(balance),
            ..
        } => format!("its balance was {balance} credits"),
        MetricReading::Credits { balance: None, .. } => "it had credits".to_owned(),
        MetricReading::Allowance { used, limit, .. } => format!("{used} of {limit} was used"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_are_described_without_a_currency() {
        let credits = |balance: Option<&str>, unlimited| MetricReading::Credits {
            balance: balance.map(str::to_owned),
            unlimited,
        };

        assert_eq!(
            reserve_summary(&credits(Some("12.5"), false)),
            "its balance was 12.5 credits"
        );
        assert_eq!(reserve_summary(&credits(None, false)), "it had credits");
        assert_eq!(
            reserve_summary(&credits(Some("0"), true)),
            "its credits had no limit"
        );
    }
}

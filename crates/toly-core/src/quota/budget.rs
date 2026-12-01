//! What is left of a key paid by use.

use serde::{Deserialize, Serialize};

/// A measured `OpenRouter` key budget, kept separate from request quota.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBudget {
    /// USD remaining, formatted as a decimal amount.
    pub remaining_usd: String,
    /// Reset interval when reported by the key service.
    pub reset_interval: Option<String>,
}

impl KeyBudget {
    /// Formats the full budget summary shared by `ls` and `dash` detail views.
    #[must_use]
    pub fn summary_line(&self, stale: bool) -> String {
        let freshness = if stale { " (stale)" } else { "" };
        let interval = self
            .reset_interval
            .as_deref()
            .map_or_else(String::new, |value| format!(" ({value})"));
        format!(
            "OpenRouter budget ${} remaining{interval}{freshness}",
            self.remaining_usd
        )
    }

    /// Formats a compact budget label for summary columns, distinct from request quota.
    #[must_use]
    pub fn compact_label(&self, stale: bool) -> String {
        let freshness = if stale { " stale" } else { "" };
        format!("budget:${}{freshness}", self.remaining_usd)
    }
}

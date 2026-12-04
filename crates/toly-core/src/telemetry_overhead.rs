//! Static and dynamic context-overhead attribution (rules, MCP servers, skills, and tools).
//!
//! Only numeric token estimates, call counts, and structural names (rule filenames, MCP server
//! names, skill names, tool categories) are stored — prompt or tool content is never retained.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Conservative byte-to-token conversion denominator (~4 UTF-8 bytes per token).
pub const BYTES_PER_ESTIMATED_TOKEN: u64 = 4;

/// Default estimated schema token overhead per configured MCP server when local schema files
/// are not directly inspectable on disk.
pub const DEFAULT_MCP_SERVER_SCHEMA_TOKENS: u64 = 1_200;

/// Estimated token overhead per declared MCP tool when a config lists tool names without schemas.
pub const DEFAULT_MCP_TOOL_SCHEMA_TOKENS: u64 = 180;

/// Minimum estimated overhead (tokens) above which a single MCP server or skill catalog is
/// highlighted as a significant constant contributor.
pub const HEAVY_OVERHEAD_THRESHOLD_TOKENS: u64 = 2_000;

/// Converts a UTF-8 byte length into a conservative token estimate (`ceil(bytes / 4)`).
#[must_use]
pub const fn estimate_tokens_from_bytes(bytes: u64) -> u64 {
    bytes.div_ceil(BYTES_PER_ESTIMATED_TOKEN)
}

/// High-level functional category of a tool invocation for dynamic context-growth attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolCategory {
    /// External MCP server tool call.
    Mcp,
    /// Skill definition load or explicit skill invocation.
    Skill,
    /// Shell / terminal command execution.
    Shell,
    /// File or directory reading.
    FileRead,
    /// File creation, patching, or editing.
    FileEdit,
    /// Codebase search, grep, glob, or symbol lookup.
    Search,
    /// Web search, HTTP fetch, or browser interaction.
    Web,
    /// Subagent spawning or inter-agent messaging.
    Subagent,
    /// Any other built-in tool.
    Other,
}

impl ToolCategory {
    /// Canonical lowercase label used in CLI tables and JSON keys.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Skill => "skill",
            Self::Shell => "shell",
            Self::FileRead => "file-read",
            Self::FileEdit => "file-edit",
            Self::Search => "search",
            Self::Web => "web",
            Self::Subagent => "subagent",
            Self::Other => "other",
        }
    }

    /// Classifies a raw provider tool name into a category and optional MCP server name.
    ///
    /// Recognizes `mcp__<server>__<tool>` (Claude/Codex), `call_mcp_tool` (Agy), and common
    /// built-in tool names across all supported CLIs.
    #[must_use]
    pub fn classify(raw_name: &str) -> (Self, Option<String>) {
        let trimmed = raw_name.trim();
        let lower = trimmed.to_ascii_lowercase();

        if let Some(rest) = trimmed.strip_prefix("mcp__") {
            let server = rest
                .split("__")
                .next()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            return (Self::Mcp, server);
        }
        if lower == "call_mcp_tool" || lower == "read_resource" || lower == "list_resources" {
            return (Self::Mcp, None);
        }
        if lower == "skill" || lower == "use_skill" {
            return (Self::Skill, None);
        }
        if matches!(
            lower.as_str(),
            "bash" | "shell" | "exec" | "run_command" | "execute" | "terminal" | "exec_command"
        ) || lower.contains("command")
        {
            return (Self::Shell, None);
        }
        if matches!(
            lower.as_str(),
            "read" | "read_file" | "view_file" | "cat" | "ls" | "list_dir"
        ) {
            return (Self::FileRead, None);
        }
        if matches!(
            lower.as_str(),
            "edit"
                | "write"
                | "edit_file"
                | "write_file"
                | "apply_patch"
                | "multi_edit"
                | "notebook_edit"
                | "change"
        ) {
            return (Self::FileEdit, None);
        }
        if matches!(
            lower.as_str(),
            "grep" | "glob" | "search" | "find" | "rg" | "explore" | "analyze" | "trace"
        ) || lower.contains("search")
        {
            if lower.contains("web") {
                return (Self::Web, None);
            }
            return (Self::Search, None);
        }
        if lower.contains("web") || lower.contains("fetch") || lower.contains("browser") {
            return (Self::Web, None);
        }
        if matches!(
            lower.as_str(),
            "agent" | "task" | "invoke_subagent" | "send_message" | "swarm"
        ) || lower.contains("subagent")
        {
            return (Self::Subagent, None);
        }
        (Self::Other, None)
    }
}

impl fmt::Display for ToolCategory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Extracts the skill directory name if `path` points to a `.../skills/<name>/SKILL.md` file.
#[must_use]
pub fn extract_skill_name_from_path(path: &str) -> Option<String> {
    let normalized = path.replace('\\', "/");
    let stripped = normalized.strip_suffix("/SKILL.md")?;
    let name = stripped.rsplit('/').next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Estimated static prompt overhead for one configured MCP server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerOverhead {
    /// Number of tool schemas discovered or declared for this server.
    pub tool_count: u64,
    /// Estimated tokens injected into the prompt by this server's tool schemas/instructions.
    pub schema_tokens_est: u64,
    /// True when measured directly from on-disk schema JSON files; false when estimated from config.
    #[serde(default)]
    pub measured_from_schemas: bool,
}

/// Estimated static prompt overhead from installed skills in a provider profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillCatalogOverhead {
    /// Number of installed `SKILL.md` files discovered for the profile.
    pub installed_count: u64,
    /// Estimated tokens injected on every turn by the skill catalog (names + descriptions).
    pub catalog_tokens_est: u64,
    /// Combined estimated tokens of full `SKILL.md` bodies (loaded on demand).
    pub total_body_tokens_est: u64,
}

/// Static non-compactable prompt overhead discovered in a provider profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticContextOverhead {
    /// Estimated tokens per rule/instruction file (e.g. `CLAUDE.md`, `AGENTS.md`, `GEMINI.md`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules_tokens_by_file: BTreeMap<String, u64>,
    /// Estimated schema tokens per configured MCP server.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_servers: BTreeMap<String, McpServerOverhead>,
    /// Installed skill catalog summary.
    #[serde(default)]
    pub skills: SkillCatalogOverhead,
}

impl StaticContextOverhead {
    /// Total estimated tokens from rule/instruction files.
    #[must_use]
    pub fn rules_total_tokens(&self) -> u64 {
        self.rules_tokens_by_file.values().copied().sum()
    }

    /// Total estimated tokens from all configured MCP server schemas.
    #[must_use]
    pub fn mcp_total_tokens(&self) -> u64 {
        self.mcp_servers
            .values()
            .map(|server| server.schema_tokens_est)
            .sum()
    }

    /// Total estimated fixed per-turn tokens attributable to rules, MCP schemas, and skill catalog.
    #[must_use]
    pub fn total_fixed_tokens_est(&self) -> u64 {
        self.rules_total_tokens()
            .saturating_add(self.mcp_total_tokens())
            .saturating_add(self.skills.catalog_tokens_est)
    }

    /// True when no rules, MCP servers, or skills were discovered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules_tokens_by_file.is_empty()
            && self.mcp_servers.is_empty()
            && self.skills.installed_count == 0
    }
}

/// Aggregated call count and estimated token volume for one tool category or MCP server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUsageAttribution {
    /// Number of invocations observed.
    pub calls: u64,
    /// Estimated tokens in tool call arguments.
    pub input_tokens_est: u64,
    /// Estimated tokens in tool results returned into live context.
    pub result_tokens_est: u64,
}

impl ToolUsageAttribution {
    /// Combined estimated tokens added by calls and results.
    #[must_use]
    pub const fn total_tokens_est(&self) -> u64 {
        self.input_tokens_est.saturating_add(self.result_tokens_est)
    }

    /// Accumulates another attribution bucket into `self`.
    pub const fn add_assign(&mut self, other: &Self) {
        self.calls = self.calls.saturating_add(other.calls);
        self.input_tokens_est = self.input_tokens_est.saturating_add(other.input_tokens_est);
        self.result_tokens_est = self
            .result_tokens_est
            .saturating_add(other.result_tokens_est);
    }
}

/// Dynamic context-growth attribution extracted numerically from session transcripts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicContextAttribution {
    /// Tool call + result token estimates grouped by [`ToolCategory`] label.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub by_category: BTreeMap<String, ToolUsageAttribution>,
    /// Tool call + result token estimates grouped by MCP server name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub by_mcp_server: BTreeMap<String, ToolUsageAttribution>,
    /// Estimated tokens loaded per skill name (from `Skill` calls or `SKILL.md` reads).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub by_skill: BTreeMap<String, u64>,
}

impl DynamicContextAttribution {
    /// Records one tool call's argument tokens (and optional MCP server attribution).
    pub fn record_call(
        &mut self,
        category: ToolCategory,
        mcp_server: Option<&str>,
        input_est: u64,
    ) {
        let entry = self
            .by_category
            .entry(category.as_str().to_owned())
            .or_default();
        entry.calls = entry.calls.saturating_add(1);
        entry.input_tokens_est = entry.input_tokens_est.saturating_add(input_est);
        if let Some(server) = mcp_server.filter(|s| !s.is_empty()) {
            let mcp_entry = self.by_mcp_server.entry(server.to_owned()).or_default();
            mcp_entry.calls = mcp_entry.calls.saturating_add(1);
            mcp_entry.input_tokens_est = mcp_entry.input_tokens_est.saturating_add(input_est);
        }
    }

    /// Records result tokens returned into context for a previously classified call.
    pub fn record_result(
        &mut self,
        category: ToolCategory,
        mcp_server: Option<&str>,
        result_est: u64,
    ) {
        let entry = self
            .by_category
            .entry(category.as_str().to_owned())
            .or_default();
        entry.result_tokens_est = entry.result_tokens_est.saturating_add(result_est);
        if let Some(server) = mcp_server.filter(|s| !s.is_empty()) {
            let mcp_entry = self.by_mcp_server.entry(server.to_owned()).or_default();
            mcp_entry.result_tokens_est = mcp_entry.result_tokens_est.saturating_add(result_est);
        }
    }

    /// Records estimated tokens loaded for a named skill.
    pub fn record_skill_load(&mut self, skill_name: &str, tokens_est: u64) {
        if skill_name.trim().is_empty() || tokens_est == 0 {
            return;
        }
        let entry = self
            .by_skill
            .entry(skill_name.trim().to_owned())
            .or_default();
        *entry = entry.saturating_add(tokens_est);
    }

    /// Accumulates another session's dynamic attribution into `self`.
    pub fn add_assign(&mut self, other: &Self) {
        for (cat, stats) in &other.by_category {
            self.by_category
                .entry(cat.clone())
                .or_default()
                .add_assign(stats);
        }
        for (server, stats) in &other.by_mcp_server {
            self.by_mcp_server
                .entry(server.clone())
                .or_default()
                .add_assign(stats);
        }
        for (skill, tokens) in &other.by_skill {
            let entry = self.by_skill.entry(skill.clone()).or_default();
            *entry = entry.saturating_add(*tokens);
        }
    }

    /// True when no dynamic tool, MCP, or skill observations were recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_category.is_empty() && self.by_mcp_server.is_empty() && self.by_skill.is_empty()
    }

    /// Sum of estimated call and result tokens across all recorded tool categories.
    #[must_use]
    pub fn total_tool_tokens_est(&self) -> u64 {
        self.by_category
            .values()
            .map(ToolUsageAttribution::total_tokens_est)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_mcp_skill_and_builtin_tools() {
        assert_eq!(
            ToolCategory::classify("mcp__ai-memory__memory_query"),
            (ToolCategory::Mcp, Some("ai-memory".to_owned()))
        );
        assert_eq!(
            ToolCategory::classify("call_mcp_tool"),
            (ToolCategory::Mcp, None)
        );
        assert_eq!(ToolCategory::classify("Skill"), (ToolCategory::Skill, None));
        assert_eq!(
            ToolCategory::classify("run_command"),
            (ToolCategory::Shell, None)
        );
        assert_eq!(
            ToolCategory::classify("read_file"),
            (ToolCategory::FileRead, None)
        );
        assert_eq!(
            ToolCategory::classify("search_web"),
            (ToolCategory::Web, None)
        );
    }

    #[test]
    fn extracts_skill_name_from_skill_md_paths() {
        assert_eq!(
            extract_skill_name_from_path("/home/user/.gemini/skills/rupicola/SKILL.md").as_deref(),
            Some("rupicola")
        );
        assert_eq!(extract_skill_name_from_path("/home/user/README.md"), None);
    }

    #[test]
    fn static_and_dynamic_overhead_aggregate_cleanly() {
        let mut static_oh = StaticContextOverhead::default();
        static_oh
            .rules_tokens_by_file
            .insert("CLAUDE.md".to_owned(), 1_200);
        static_oh.mcp_servers.insert(
            "gortex".to_owned(),
            McpServerOverhead {
                tool_count: 20,
                schema_tokens_est: 4_500,
                measured_from_schemas: true,
            },
        );
        static_oh.skills = SkillCatalogOverhead {
            installed_count: 10,
            catalog_tokens_est: 800,
            total_body_tokens_est: 25_000,
        };
        assert_eq!(static_oh.total_fixed_tokens_est(), 6_500);

        let mut dyn_a = DynamicContextAttribution::default();
        dyn_a.record_call(ToolCategory::Mcp, Some("gortex"), 100);
        dyn_a.record_result(ToolCategory::Mcp, Some("gortex"), 900);
        dyn_a.record_skill_load("rupicola", 1_400);

        let mut dyn_b = DynamicContextAttribution::default();
        dyn_b.add_assign(&dyn_a);
        assert_eq!(dyn_b.total_tool_tokens_est(), 1_000);
        assert_eq!(dyn_b.by_mcp_server["gortex"].calls, 1);
        assert_eq!(dyn_b.by_skill["rupicola"], 1_400);
    }
}

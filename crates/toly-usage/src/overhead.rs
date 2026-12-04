//! Static profile scanner estimating fixed non-compactable prompt overhead
//! (rules, MCP tool schemas, and installed skill catalogs) per provider profile.
//!
//! Reads file sizes and structural headers only; prompt or instruction text is never retained.

use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use toly_core::{
    DEFAULT_MCP_SERVER_SCHEMA_TOKENS, DEFAULT_MCP_TOOL_SCHEMA_TOKENS, McpServerOverhead,
    ProviderKind, SkillCatalogOverhead, StaticContextOverhead, estimate_tokens_from_bytes,
};

/// Maximum single file size read when scanning rules, skills, or MCP schemas (2 MiB).
const MAX_OVERHEAD_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Estimated bytes of catalog metadata per skill when a `SKILL.md` has no YAML frontmatter.
const FALLBACK_SKILL_CATALOG_BYTES: u64 = 160;

/// Scans `state_root` for static prompt overhead (rules, MCP schemas, and installed skills).
#[must_use]
pub fn scan_static_overhead(provider: ProviderKind, state_root: &Path) -> StaticContextOverhead {
    let mut overhead = StaticContextOverhead::default();
    match provider {
        ProviderKind::Agy => scan_agy(state_root, &mut overhead),
        ProviderKind::Claude => scan_claude(state_root, &mut overhead),
        ProviderKind::Codex => scan_codex(state_root, &mut overhead),
        ProviderKind::Opencode => scan_opencode(state_root, &mut overhead),
        ProviderKind::Copilot => scan_copilot(state_root, &mut overhead),
    }
    overhead
}

fn scan_agy(root: &Path, out: &mut StaticContextOverhead) {
    record_rule_file(&root.join(".gemini/GEMINI.md"), "GEMINI.md", out);
    let cli_root = root.join(".gemini/antigravity-cli");
    scan_mcp_schema_dir(&cli_root.join("mcp"), out);

    let mut seen_skills = HashSet::new();
    for dir in [
        cli_root.join("skills"),
        cli_root.join("builtin/skills"),
        root.join(".gemini/config/skills"),
        root.join(".agents/skills"),
    ] {
        scan_skills_dir(&dir, &mut seen_skills, &mut out.skills);
    }
}

fn scan_claude(root: &Path, out: &mut StaticContextOverhead) {
    record_rule_file(&root.join("CLAUDE.md"), "CLAUDE.md", out);
    record_markdown_dir(&root.join("agents"), "agents", out);
    record_markdown_dir(&root.join("commands"), "commands", out);

    scan_json_mcp_servers(&root.join(".claude.json"), "mcpServers", out);
    scan_json_mcp_servers(&root.join("settings.json"), "mcpServers", out);

    let mut seen_skills = HashSet::new();
    scan_skills_dir(&root.join("skills"), &mut seen_skills, &mut out.skills);
}

fn scan_codex(root: &Path, out: &mut StaticContextOverhead) {
    record_rule_file(&root.join("AGENTS.md"), "AGENTS.md", out);
    record_markdown_dir(&root.join("rules"), "rules", out);
    scan_codex_config_mcp(&root.join("config.toml"), out);

    let mut seen_skills = HashSet::new();
    scan_skills_dir(&root.join("skills"), &mut seen_skills, &mut out.skills);
}

fn scan_opencode(root: &Path, out: &mut StaticContextOverhead) {
    let cfg_root = root.join(".config/opencode");
    record_rule_file(&cfg_root.join("AGENTS.md"), "AGENTS.md", out);
    record_markdown_dir(&cfg_root.join("commands"), "commands", out);
    scan_json_mcp_servers(&cfg_root.join("opencode.json"), "mcp", out);

    let mut seen_skills = HashSet::new();
    for dir in [cfg_root.join("skills"), root.join(".agents/skills")] {
        scan_skills_dir(&dir, &mut seen_skills, &mut out.skills);
    }
}

fn scan_copilot(root: &Path, out: &mut StaticContextOverhead) {
    record_rule_file(
        &root.join("copilot-instructions.md"),
        "copilot-instructions.md",
        out,
    );
}

fn record_rule_file(path: &Path, label: &str, out: &mut StaticContextOverhead) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if !meta.is_file() || meta.len() == 0 {
        return;
    }
    let tokens = estimate_tokens_from_bytes(meta.len().min(MAX_OVERHEAD_FILE_BYTES));
    if tokens > 0 {
        let entry = out
            .rules_tokens_by_file
            .entry(label.to_owned())
            .or_default();
        *entry = entry.saturating_add(tokens);
    }
}

fn record_markdown_dir(dir: &Path, label: &str, out: &mut StaticContextOverhead) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut total_bytes: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("md") {
            total_bytes = total_bytes.saturating_add(meta.len().min(MAX_OVERHEAD_FILE_BYTES));
        }
    }
    let tokens = estimate_tokens_from_bytes(total_bytes);
    if tokens > 0 {
        let entry = out
            .rules_tokens_by_file
            .entry(format!("{label}/*.md"))
            .or_default();
        *entry = entry.saturating_add(tokens);
    }
}

/// Measures exact MCP tool schema sizes from `<mcp_dir>/<server>/*.json` and `instructions.md`.
fn scan_mcp_schema_dir(mcp_dir: &Path, out: &mut StaticContextOverhead) {
    let Ok(servers) = fs::read_dir(mcp_dir) else {
        return;
    };
    for server_entry in servers.flatten() {
        let server_path = server_entry.path();
        let Ok(meta) = server_entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let Some(server_name) = server_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(files) = fs::read_dir(&server_path) else {
            continue;
        };
        let mut tool_count = 0u64;
        let mut total_bytes = 0u64;
        for file_entry in files.flatten() {
            let fpath = file_entry.path();
            let Ok(fmeta) = file_entry.metadata() else {
                continue;
            };
            if !fmeta.is_file() {
                continue;
            }
            let ext = fpath.extension().and_then(|e| e.to_str());
            if ext == Some("json") {
                tool_count = tool_count.saturating_add(1);
                total_bytes = total_bytes.saturating_add(fmeta.len().min(MAX_OVERHEAD_FILE_BYTES));
            } else if ext == Some("md") {
                total_bytes = total_bytes.saturating_add(fmeta.len().min(MAX_OVERHEAD_FILE_BYTES));
            }
        }
        if tool_count > 0 || total_bytes > 0 {
            out.mcp_servers.insert(
                server_name,
                McpServerOverhead {
                    tool_count,
                    schema_tokens_est: estimate_tokens_from_bytes(total_bytes),
                    measured_from_schemas: true,
                },
            );
        }
    }
}

/// Reads configured MCP server names from a JSON config object (e.g. `.claude.json` or `opencode.json`).
fn scan_json_mcp_servers(path: &Path, field: &str, out: &mut StaticContextOverhead) {
    let Ok(bytes) = read_bounded(path) else {
        return;
    };
    let Ok(root) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let Some(servers) = root.get(field).and_then(Value::as_object) else {
        return;
    };
    for (name, cfg) in servers {
        if cfg
            .get("enabled")
            .and_then(Value::as_bool)
            .is_some_and(|enabled| !enabled)
        {
            continue;
        }
        out.mcp_servers
            .entry(name.clone())
            .or_insert(McpServerOverhead {
                tool_count: 0,
                schema_tokens_est: DEFAULT_MCP_SERVER_SCHEMA_TOKENS,
                measured_from_schemas: false,
            });
    }
}

/// Extracts `[mcp_servers.<name>]` and `[mcp_servers.<name>.tools.<tool>]` sections from Codex `config.toml`.
fn scan_codex_config_mcp(path: &Path, out: &mut StaticContextOverhead) {
    let Ok(bytes) = read_bounded(path) else {
        return;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return;
    };
    let mut tools_by_server: BTreeMap<String, u64> = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(section) = trimmed.strip_prefix("[mcp_servers.") else {
            continue;
        };
        let Some(inner) = section.strip_suffix(']') else {
            continue;
        };
        let mut parts = inner.split('.');
        let Some(server) = parts.next().map(|s| s.trim_matches('"').trim()) else {
            continue;
        };
        if server.is_empty() {
            continue;
        }
        let count = tools_by_server.entry(server.to_owned()).or_default();
        if parts.next() == Some("tools") && parts.next().is_some() {
            *count = count.saturating_add(1);
        }
    }
    for (server, tool_count) in tools_by_server {
        let schema_tokens_est = if tool_count > 0 {
            tool_count
                .saturating_mul(DEFAULT_MCP_TOOL_SCHEMA_TOKENS)
                .max(DEFAULT_MCP_SERVER_SCHEMA_TOKENS)
        } else {
            DEFAULT_MCP_SERVER_SCHEMA_TOKENS
        };
        out.mcp_servers.insert(
            server,
            McpServerOverhead {
                tool_count,
                schema_tokens_est,
                measured_from_schemas: false,
            },
        );
    }
}

fn scan_skills_dir(dir: &Path, seen: &mut HashSet<String>, out: &mut SkillCatalogOverhead) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let skill_dir = entry.path();
        if !skill_dir.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let skill_file = skill_dir.join("SKILL.md");
        let Ok(meta) = fs::metadata(&skill_file) else {
            continue;
        };
        if !meta.is_file() || !seen.insert(name) {
            continue;
        }
        let body_bytes = meta.len().min(MAX_OVERHEAD_FILE_BYTES);
        let catalog_bytes = read_bounded(&skill_file)
            .ok()
            .and_then(|b| std::str::from_utf8(&b).ok().map(frontmatter_catalog_bytes))
            .unwrap_or(FALLBACK_SKILL_CATALOG_BYTES);

        out.installed_count = out.installed_count.saturating_add(1);
        out.catalog_tokens_est = out
            .catalog_tokens_est
            .saturating_add(estimate_tokens_from_bytes(catalog_bytes));
        out.total_body_tokens_est = out
            .total_body_tokens_est
            .saturating_add(estimate_tokens_from_bytes(body_bytes));
    }
}

/// Returns the byte length of YAML frontmatter (`--- ... ---`) at the top of a `SKILL.md`.
fn frontmatter_catalog_bytes(text: &str) -> u64 {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return FALLBACK_SKILL_CATALOG_BYTES;
    }
    let mut bytes = 0u64;
    for line in lines {
        if line.trim() == "---" {
            return bytes.max(FALLBACK_SKILL_CATALOG_BYTES / 2);
        }
        bytes = bytes.saturating_add(line.len() as u64 + 1);
    }
    FALLBACK_SKILL_CATALOG_BYTES
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_OVERHEAD_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "overhead file exceeded size cap",
        ));
    }
    fs::read(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn scans_agy_rules_mcp_schemas_and_skill_catalog() {
        let dir = TempDir::new().expect("tempdir");
        let gemini = dir.path().join(".gemini");
        let mcp_dir = gemini.join("antigravity-cli/mcp/ai-memory");
        let skill_dir = gemini.join("antigravity-cli/skills/rupicola");
        fs::create_dir_all(&mcp_dir).expect("mcp dir");
        fs::create_dir_all(&skill_dir).expect("skill dir");

        fs::write(gemini.join("GEMINI.md"), "x".repeat(400)).expect("rules");
        fs::write(mcp_dir.join("memory_query.json"), "{}".repeat(200)).expect("tool1");
        fs::write(mcp_dir.join("memory_status.json"), "{}".repeat(100)).expect("tool2");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: rupicola\ndescription: UI review workflow for graphical interfaces.\n---\n# Body\n"
                .to_owned()
                + &"word ".repeat(400),
        )
        .expect("skill");

        let oh = scan_static_overhead(ProviderKind::Agy, dir.path());
        assert_eq!(oh.rules_total_tokens(), 100);
        assert_eq!(oh.mcp_servers["ai-memory"].tool_count, 2);
        assert!(oh.mcp_servers["ai-memory"].measured_from_schemas);
        assert_eq!(oh.mcp_servers["ai-memory"].schema_tokens_est, 150);
        assert_eq!(oh.skills.installed_count, 1);
        assert!(oh.skills.catalog_tokens_est > 0);
        assert!(oh.skills.total_body_tokens_est > oh.skills.catalog_tokens_est);
    }

    #[test]
    fn scans_codex_mcp_sections_from_config_toml() {
        let dir = TempDir::new().expect("tempdir");
        fs::write(
            dir.path().join("config.toml"),
            "[mcp_servers.gortex]\ncommand = \"gortex\"\n[mcp_servers.gortex.tools.analyze]\n[mcp_servers.gortex.tools.search]\n[mcp_servers.ai-memory]\ncommand = \"ai-memory\"\n",
        )
        .expect("config");

        let oh = scan_static_overhead(ProviderKind::Codex, dir.path());
        assert_eq!(oh.mcp_servers["gortex"].tool_count, 2);
        assert_eq!(oh.mcp_servers["ai-memory"].tool_count, 0);
        assert!(!oh.mcp_servers["gortex"].measured_from_schemas);
    }
}

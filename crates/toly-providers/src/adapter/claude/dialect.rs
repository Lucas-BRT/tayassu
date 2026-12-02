//! The options of Claude Code and how it is told what a run asks for.

use crate::translation::parse::Takes::{Many, Nothing, One, Optional};
use crate::translation::parse::{Grammar, Modes, Opt, Role, Words};
use crate::translation::{ArgDialect, LaunchIntent, Loss, LossKind, Translation, owned};
use LossKind::{Other, Restricts, Session, Unknown, Widens};
use toly_core::ResumeMode;

const CLAUDE_MODES: Modes = Modes {
    ordinary: &[],
    widens: &["acceptEdits", "auto", "bypassPermissions"],
    restricts: &["manual", "dontAsk"],
};

const CLAUDE_GRAMMAR: Grammar = Grammar {
    options: &[
        Opt::new(&["-p", "--print"], Nothing, Role::Headless),
        Opt::new(&["--model"], One, Role::Model),
        Opt::new(&["--permission-mode"], One, Role::Mode(CLAUDE_MODES)),
        Opt::lost(
            &["--tools", "--disallowedTools", "--disallowed-tools"],
            Many,
            Restricts,
        ),
        Opt::lost(
            &["--restricted", "--safe-mode", "--strict-mcp-config"],
            Nothing,
            Restricts,
        ),
        Opt::lost(&["--disable-slash-commands"], Nothing, Restricts),
        Opt::lost(&["--max-budget-usd"], One, Restricts),
        Opt::lost(
            &["--allowedTools", "--allowed-tools", "--add-dir"],
            Many,
            Widens,
        ),
        Opt::lost(
            &[
                "--dangerously-skip-permissions",
                "--allow-dangerously-skip-permissions",
            ],
            Nothing,
            Widens,
        ),
        Opt::lost(&["-c", "--continue", "--fork-session"], Nothing, Session),
        Opt::lost(
            &["-r", "--resume", "--from-pr", "--teleport"],
            Optional,
            Session,
        ),
        Opt::lost(&["--session-id"], One, Session),
        Opt::lost(
            &[
                "--effort",
                "--agent",
                "--agents",
                "--output-format",
                "--input-format",
            ],
            One,
            Other,
        ),
        Opt::lost(
            &[
                "--append-system-prompt",
                "--system-prompt",
                "--json-schema",
                "--fallback-model",
            ],
            One,
            Other,
        ),
        Opt::lost(
            &["--settings", "--setting-sources", "-n", "--name"],
            One,
            Unknown,
        ),
        Opt::lost(&["--mcp-config"], Many, Other),
        Opt::lost(&["-d", "--debug", "-w", "--worktree"], Optional, Other),
        Opt::lost(&["--verbose"], Nothing, Other),
    ],
    words: Words::Prompt,
    headless_command: None,
    session_commands: &[],
    resume_options: &[
        "-c",
        "--continue",
        "-r",
        "--resume",
        "--from-pr",
        "--teleport",
    ],
    commands: &[
        "agents",
        "attach",
        "auth",
        "auto-mode",
        "doctor",
        "gateway",
        "import",
        "install",
        "logs",
        "mcp",
        "plugin",
        "plugins",
        "purge",
        "respawn",
        "rm",
        "setup-token",
        "stop",
        "kill",
        "ultrareview",
        "update",
        "upgrade",
    ],
};

/// How Claude Code words what a run asks for.
pub(super) struct ClaudeDialect;

pub(super) static DIALECT: ClaudeDialect = ClaudeDialect;

impl ArgDialect for ClaudeDialect {
    fn resumes(&self, args: &[String]) -> bool {
        CLAUDE_GRAMMAR.resumes(args)
    }

    fn resume_args(&self, mode: &ResumeMode) -> Option<Vec<String>> {
        match mode {
            ResumeMode::Last => Some(owned(&["--continue"])),
            ResumeMode::Id(id) => Some(owned(&["--resume", id.as_str()])),
            ResumeMode::Picker => Some(owned(&["--resume"])),
        }
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        CLAUDE_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut args = Vec::new();
        if intent.headless {
            args.extend(owned(&["-p"]));
        }
        if let Some(model) = model {
            args.extend(owned(&["--model", model]));
        }
        if intent.plan {
            args.extend(owned(&["--permission-mode", "plan"]));
        }
        // After `--`, a prompt that names a subcommand or starts with `-` stays a prompt.
        if let Some(prompt) = &intent.prompt {
            args.extend(owned(&["--", prompt]));
        }
        Translation {
            args,
            losses: Vec::new(),
        }
    }
}

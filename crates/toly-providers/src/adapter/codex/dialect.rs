//! The options of Codex CLI and how it is told what a run asks for.

use crate::translation::parse::Takes::{Many, Nothing, One};
use crate::translation::parse::{Grammar, Opt, Role, Words};
use crate::translation::{ArgDialect, LaunchIntent, Loss, LossKind, Translation, owned};
use LossKind::{Other, Restricts, Unknown, Widens};
use toly_core::ResumeMode;

fn codex_sandbox(mode: &str) -> LossKind {
    match mode {
        "read-only" | "workspace-write" => Restricts,
        "danger-full-access" => Widens,
        _ => Unknown,
    }
}

fn codex_approval(policy: &str) -> LossKind {
    match policy {
        "on-request" | "untrusted" => Restricts,
        "never" => Widens,
        _ => Unknown,
    }
}

const CODEX_GRAMMAR: Grammar = Grammar {
    options: &[
        Opt::new(&["-m", "--model"], One, Role::Model),
        Opt::new(&["-s", "--sandbox"], One, Role::LostByValue(codex_sandbox)),
        Opt::new(
            &["-a", "--ask-for-approval"],
            One,
            Role::LostByValue(codex_approval),
        ),
        Opt::lost(
            &[
                "--dangerously-bypass-approvals-and-sandbox",
                "--dangerously-bypass-hook-trust",
            ],
            Nothing,
            Widens,
        ),
        Opt::lost(
            &["--approve-for-me", "--search", "--trust", "--ignore-rules"],
            Nothing,
            Widens,
        ),
        Opt::lost(&["--add-dir"], One, Widens),
        // A setting or a profile can change anything, the sandbox included.
        Opt::lost(
            &["-c", "--config", "-p", "--profile", "--enable", "--disable"],
            One,
            Unknown,
        ),
        Opt::lost(&["-i", "--image"], Many, Other),
        Opt::lost(
            &[
                "-C",
                "--cd",
                "--local-provider",
                "--color",
                "--output-schema",
            ],
            One,
            Other,
        ),
        Opt::lost(&["-o", "--output-last-message"], One, Other),
        Opt::lost(
            &[
                "--oss",
                "--worktree",
                "--no-alt-screen",
                "--no-daemon",
                "--json",
            ],
            Nothing,
            Other,
        ),
        Opt::lost(&["--skip-git-repo-check", "--ephemeral"], Nothing, Other),
    ],
    words: Words::Prompt,
    headless_command: Some((&["exec", "e"], Words::Prompt)),
    session_commands: &["resume", "fork"],
    resume_options: &[],
    commands: &[
        "agents",
        "review",
        "login",
        "logout",
        "mcp",
        "plugin",
        "app-server",
        "remote-control",
        "completion",
        "update",
        "doctor",
        "sandbox",
        "debug",
        "apply",
        "a",
        "queue",
        "archive",
        "delete",
        "migrate-rollouts",
        "migrate-nfs-db",
        "unarchive",
        "cloud",
        "exec-server",
        "features",
        "help",
    ],
};

/// How Codex CLI words what a run asks for.
pub(super) struct CodexDialect;

pub(super) static DIALECT: CodexDialect = CodexDialect;

impl ArgDialect for CodexDialect {
    fn resumes(&self, args: &[String]) -> bool {
        CODEX_GRAMMAR.resumes(args)
    }

    fn resume_args(&self, mode: &ResumeMode) -> Option<Vec<String>> {
        match mode {
            ResumeMode::Last => Some(owned(&["resume", "--last"])),
            ResumeMode::Id(id) => Some(owned(&["resume", id.as_str()])),
            ResumeMode::Picker => Some(owned(&["resume"])),
        }
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        CODEX_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut args = Vec::new();
        if intent.headless {
            args.extend(owned(&["exec"]));
        }
        if let Some(model) = model {
            args.extend(owned(&["--model", model]));
        }
        if let Some(prompt) = &intent.prompt {
            args.extend(owned(&["--", prompt]));
        }
        Translation {
            args,
            losses: intent.plan.then(Loss::plan_mode).into_iter().collect(),
        }
    }
}

//! The options of `OpenCode` and how it is told what a run asks for.

use crate::translation::parse::Takes::{Nothing, One, Optional};
use crate::translation::parse::{Grammar, Opt, Role, Words};
use crate::translation::{ArgDialect, LaunchIntent, Loss, LossKind, Translation, owned};
use LossKind::{Other, Session, Widens};
use toly_core::ResumeMode;

const OPENCODE_GRAMMAR: Grammar = Grammar {
    options: &[
        Opt::new(&["--prompt"], One, Role::Prompt { headless: false }),
        Opt::new(&["-m", "--model"], One, Role::Model),
        Opt::lost(&["--auto"], Nothing, Widens),
        Opt::lost(&["-c", "--continue", "--fork"], Nothing, Session),
        Opt::lost(&["-s", "--session"], One, Session),
        Opt::lost(
            &[
                "--agent",
                "--format",
                "-f",
                "--file",
                "--title",
                "--server",
                "--log-level",
            ],
            One,
            Other,
        ),
        Opt::lost(
            &["--standalone", "--thinking", "--archived", "--print-logs"],
            Nothing,
            Other,
        ),
        Opt::lost(&["-w", "--worktree"], Optional, Other),
    ],
    // A bare word is the directory to start in.
    words: Words::NotAPrompt,
    headless_command: Some((&["run"], Words::Message)),
    session_commands: &[],
    resume_options: &["-c", "--continue", "-s", "--session"],
    commands: &[
        "upgrade",
        "update",
        "uninstall",
        "acp",
        "api",
        "debug",
        "auth",
        "mcp",
        "plugin",
        "models",
        "stats",
        "mini",
        "session",
        "service",
        "reload",
        "machine",
        "pair",
        "serve",
    ],
};

/// How `OpenCode` words what a run asks for.
pub(super) struct OpencodeDialect;

pub(super) static DIALECT: OpencodeDialect = OpencodeDialect;

impl ArgDialect for OpencodeDialect {
    fn resumes(&self, args: &[String]) -> bool {
        OPENCODE_GRAMMAR.resumes(args)
    }

    fn resume_args(&self, mode: &ResumeMode) -> Option<Vec<String>> {
        match mode {
            ResumeMode::Last => Some(owned(&["--continue"])),
            ResumeMode::Id(id) => Some(owned(&["--session", id.as_str()])),
            ResumeMode::Picker => None,
        }
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        OPENCODE_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut written = Translation::default();
        if intent.headless {
            written.args.extend(owned(&["run"]));
        }
        match model {
            Some(model) if intent.headless => {
                written.args.extend(owned(&["--model", model]));
            }
            // Only `run` has an option for the model.
            Some(model) => written
                .losses
                .push(Loss::new(format!("model {model}"), LossKind::Model)),
            None => {}
        }
        if intent.plan {
            written.losses.push(Loss::plan_mode());
        }
        if let Some(prompt) = &intent.prompt {
            if intent.headless {
                if prompt.starts_with('-') {
                    written.args.extend(owned(&["--"]));
                }
                written.args.push(prompt.clone());
            } else {
                written.args.push(format!("--prompt={prompt}"));
            }
        }
        written
    }
}

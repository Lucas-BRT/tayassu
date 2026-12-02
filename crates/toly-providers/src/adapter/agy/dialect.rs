//! The options of agy and how it is told what a run asks for.

use crate::translation::parse::Takes::{Nothing, One};
use crate::translation::parse::{Grammar, Modes, Opt, Role, Words};
use crate::translation::{ArgDialect, LaunchIntent, Loss, LossKind, Translation, owned};
use LossKind::{Other, Restricts, Session, Unknown, Widens};
use toly_core::ResumeMode;

const AGY_MODES: Modes = Modes {
    ordinary: &[],
    widens: &["accept-edits", "auto"],
    restricts: &[],
};

const AGY_GRAMMAR: Grammar = Grammar {
    options: &[
        Opt::new(
            &["-p", "--print", "--prompt"],
            One,
            Role::Prompt { headless: true },
        ),
        Opt::new(
            &["-i", "--prompt-interactive"],
            One,
            Role::Prompt { headless: false },
        ),
        Opt::new(&["--model"], One, Role::Model),
        Opt::new(&["--mode"], One, Role::Mode(AGY_MODES)),
        Opt::lost(
            &["--sandbox", "--disable-slash-commands"],
            Nothing,
            Restricts,
        ),
        Opt::lost(&["--dangerously-skip-permissions"], Nothing, Widens),
        Opt::lost(&["--add-dir"], One, Widens),
        Opt::lost(&["-c", "--continue"], Nothing, Session),
        Opt::lost(&["--conversation", "-r", "--resume"], One, Session),
        Opt::lost(
            &[
                "--effort",
                "--agent",
                "--output-format",
                "--input-format",
                "--print-timeout",
            ],
            One,
            Other,
        ),
        Opt::lost(&["--json-schema", "--log-file", "--project"], One, Other),
        Opt::lost(&["--settings"], One, Unknown),
        Opt::lost(
            &["--new-project", "--remote-agent", "--remote-control"],
            Nothing,
            Other,
        ),
    ],
    words: Words::NotAPrompt,
    headless_command: None,
    session_commands: &[],
    resume_options: &["-c", "--continue", "--conversation", "-r", "--resume"],
    commands: &[
        "acp",
        "agent",
        "agents",
        "changelog",
        "conversations",
        "help",
        "install",
        "mcp",
        "mic-serve",
        "models",
        "plugin",
        "plugins",
        "remote-control",
        "update",
    ],
};

/// How agy words what a run asks for.
pub(super) struct AgyDialect;

pub(super) static DIALECT: AgyDialect = AgyDialect;

impl ArgDialect for AgyDialect {
    fn resumes(&self, args: &[String]) -> bool {
        AGY_GRAMMAR.resumes(args)
    }

    fn resume_args(&self, mode: &ResumeMode) -> Option<Vec<String>> {
        match mode {
            ResumeMode::Last => Some(owned(&["--continue"])),
            ResumeMode::Id(id) => Some(owned(&["--resume", id.as_str()])),
            ResumeMode::Picker => None,
        }
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        AGY_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut written = Translation::default();
        if let Some(model) = model {
            written.args.extend(owned(&["--model", model]));
        }
        if intent.plan {
            written.args.extend(owned(&["--mode", "plan"]));
        }
        match &intent.prompt {
            Some(prompt) => {
                let option = if intent.headless {
                    "--print"
                } else {
                    "--prompt-interactive"
                };
                written.args.push(format!("{option}={prompt}"));
            }
            None if intent.headless => written.losses.push(Loss::headless_without_prompt()),
            None => {}
        }
        written
    }
}

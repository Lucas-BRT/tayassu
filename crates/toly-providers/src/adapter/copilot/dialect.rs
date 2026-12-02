//! The options of GitHub Copilot CLI and how it is told what a run asks for.

use crate::translation::parse::Takes::{Many, Nothing, One, Optional};
use crate::translation::parse::{Grammar, Modes, Opt, Role, Words};
use crate::translation::{ArgDialect, LaunchIntent, Loss, LossKind, Translation, owned};
use LossKind::{Other, Restricts, Session, Widens};
use toly_core::ResumeMode;

const COPILOT_MODES: Modes = Modes {
    ordinary: &["interactive"],
    widens: &["autopilot"],
    restricts: &[],
};

const COPILOT_GRAMMAR: Grammar = Grammar {
    options: &[
        Opt::new(&["-p", "--prompt"], One, Role::Prompt { headless: true }),
        Opt::new(
            &["-i", "--interactive"],
            One,
            Role::Prompt { headless: false },
        ),
        Opt::new(&["--model"], One, Role::Model),
        Opt::new(&["--plan"], Nothing, Role::Plan),
        Opt::new(&["--mode"], One, Role::Mode(COPILOT_MODES)),
        Opt::lost(
            &[
                "--deny-tool",
                "--deny-url",
                "--available-tools",
                "--excluded-tools",
            ],
            Many,
            Restricts,
        ),
        Opt::lost(&["--sandbox", "--disallow-temp-dir"], Nothing, Restricts),
        Opt::lost(
            &["--max-ai-credits", "--max-autopilot-continues"],
            One,
            Restricts,
        ),
        Opt::lost(&["--allow-tool", "--allow-url"], Many, Widens),
        Opt::lost(&["--add-dir"], One, Widens),
        Opt::lost(
            &[
                "--allow-all",
                "--allow-all-paths",
                "--allow-all-tools",
                "--allow-all-urls",
            ],
            Nothing,
            Widens,
        ),
        Opt::lost(
            &[
                "--yolo",
                "--assisted-approval",
                "--autopilot",
                "--trust-folder",
            ],
            Nothing,
            Widens,
        ),
        Opt::lost(&["--continue"], Nothing, Session),
        Opt::lost(&["-r", "--resume", "--connect"], Optional, Session),
        Opt::lost(&["--session-id"], One, Session),
        Opt::lost(
            &[
                "--reasoning-effort",
                "--agent",
                "--output-format",
                "-C",
                "--stream",
            ],
            One,
            Other,
        ),
        Opt::lost(
            &["-s", "--silent", "--no-color", "--banner"],
            Nothing,
            Other,
        ),
    ],
    words: Words::NotAPrompt,
    headless_command: None,
    session_commands: &[],
    resume_options: &["--continue", "-r", "--resume"],
    commands: &[
        "app",
        "login",
        "help",
        "init",
        "config",
        "update",
        "version",
        "workflow",
        "sessions",
        "memories",
        "plugin",
        "mcp",
        "skill",
        "instruction",
        "lsp",
        "sandbox",
        "completion",
        "acp",
        "billing",
    ],
};

/// How GitHub Copilot CLI words what a run asks for.
pub(super) struct CopilotDialect;

pub(super) static DIALECT: CopilotDialect = CopilotDialect;

impl ArgDialect for CopilotDialect {
    fn resumes(&self, args: &[String]) -> bool {
        COPILOT_GRAMMAR.resumes(args)
    }

    fn resume_args(&self, mode: &ResumeMode) -> Option<Vec<String>> {
        match mode {
            ResumeMode::Last => Some(owned(&["--continue"])),
            ResumeMode::Id(id) => Some(owned(&["--resume", id.as_str()])),
            ResumeMode::Picker => Some(owned(&["--resume"])),
        }
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        COPILOT_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut written = Translation::default();
        if let Some(model) = model {
            written.args.extend(owned(&["--model", model]));
        }
        if intent.plan {
            written.args.extend(owned(&["--plan"]));
        }
        match &intent.prompt {
            Some(prompt) => {
                let option = if intent.headless {
                    "--prompt"
                } else {
                    "--interactive"
                };
                written.args.push(format!("{option}={prompt}"));
            }
            None if intent.headless => written.losses.push(Loss::headless_without_prompt()),
            None => {}
        }
        written
    }
}

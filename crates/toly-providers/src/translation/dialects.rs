//! The dialect of each built-in CLI.

use super::parse::{Grammar, Modes, Opt, Role, Takes, Words};
use super::{ArgDialect, LaunchIntent, Loss, LossKind, Translation};

use LossKind::{Other, Restricts, Session, Unknown, Widens};
use Takes::{Many, Nothing, One, Optional};

const fn opt(names: &'static [&'static str], takes: Takes, role: Role) -> Opt {
    Opt { names, takes, role }
}

const fn lost(names: &'static [&'static str], takes: Takes, kind: LossKind) -> Opt {
    opt(names, takes, Role::Lost(kind))
}

const CLAUDE_MODES: Modes = Modes {
    ordinary: &[],
    widens: &["acceptEdits", "auto", "bypassPermissions"],
    restricts: &["manual", "dontAsk"],
};

const COPILOT_MODES: Modes = Modes {
    ordinary: &["interactive"],
    widens: &["autopilot"],
    restricts: &[],
};

const AGY_MODES: Modes = Modes {
    ordinary: &[],
    widens: &["accept-edits", "auto"],
    restricts: &[],
};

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

const CLAUDE_GRAMMAR: Grammar = Grammar {
    options: &[
        opt(&["-p", "--print"], Nothing, Role::Headless),
        opt(&["--model"], One, Role::Model),
        opt(&["--permission-mode"], One, Role::Mode(CLAUDE_MODES)),
        lost(
            &["--tools", "--disallowedTools", "--disallowed-tools"],
            Many,
            Restricts,
        ),
        lost(
            &["--restricted", "--safe-mode", "--strict-mcp-config"],
            Nothing,
            Restricts,
        ),
        lost(&["--disable-slash-commands"], Nothing, Restricts),
        lost(&["--max-budget-usd"], One, Restricts),
        lost(
            &["--allowedTools", "--allowed-tools", "--add-dir"],
            Many,
            Widens,
        ),
        lost(
            &[
                "--dangerously-skip-permissions",
                "--allow-dangerously-skip-permissions",
            ],
            Nothing,
            Widens,
        ),
        lost(&["-c", "--continue", "--fork-session"], Nothing, Session),
        lost(
            &["-r", "--resume", "--from-pr", "--teleport"],
            Optional,
            Session,
        ),
        lost(&["--session-id"], One, Session),
        lost(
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
        lost(
            &[
                "--append-system-prompt",
                "--system-prompt",
                "--json-schema",
                "--fallback-model",
            ],
            One,
            Other,
        ),
        lost(
            &["--settings", "--setting-sources", "-n", "--name"],
            One,
            Unknown,
        ),
        lost(&["--mcp-config"], Many, Other),
        lost(&["-d", "--debug", "-w", "--worktree"], Optional, Other),
        lost(&["--verbose"], Nothing, Other),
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

const CODEX_GRAMMAR: Grammar = Grammar {
    options: &[
        opt(&["-m", "--model"], One, Role::Model),
        opt(&["-s", "--sandbox"], One, Role::LostByValue(codex_sandbox)),
        opt(
            &["-a", "--ask-for-approval"],
            One,
            Role::LostByValue(codex_approval),
        ),
        lost(
            &[
                "--dangerously-bypass-approvals-and-sandbox",
                "--dangerously-bypass-hook-trust",
            ],
            Nothing,
            Widens,
        ),
        lost(
            &["--approve-for-me", "--search", "--trust", "--ignore-rules"],
            Nothing,
            Widens,
        ),
        lost(&["--add-dir"], One, Widens),
        // A setting or a profile can change anything, the sandbox included.
        lost(
            &["-c", "--config", "-p", "--profile", "--enable", "--disable"],
            One,
            Unknown,
        ),
        lost(&["-i", "--image"], Many, Other),
        lost(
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
        lost(&["-o", "--output-last-message"], One, Other),
        lost(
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
        lost(&["--skip-git-repo-check", "--ephemeral"], Nothing, Other),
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

const COPILOT_GRAMMAR: Grammar = Grammar {
    options: &[
        opt(&["-p", "--prompt"], One, Role::Prompt { headless: true }),
        opt(
            &["-i", "--interactive"],
            One,
            Role::Prompt { headless: false },
        ),
        opt(&["--model"], One, Role::Model),
        opt(&["--plan"], Nothing, Role::Plan),
        opt(&["--mode"], One, Role::Mode(COPILOT_MODES)),
        lost(
            &[
                "--deny-tool",
                "--deny-url",
                "--available-tools",
                "--excluded-tools",
            ],
            Many,
            Restricts,
        ),
        lost(&["--sandbox", "--disallow-temp-dir"], Nothing, Restricts),
        lost(
            &["--max-ai-credits", "--max-autopilot-continues"],
            One,
            Restricts,
        ),
        lost(&["--allow-tool", "--allow-url"], Many, Widens),
        lost(&["--add-dir"], One, Widens),
        lost(
            &[
                "--allow-all",
                "--allow-all-paths",
                "--allow-all-tools",
                "--allow-all-urls",
            ],
            Nothing,
            Widens,
        ),
        lost(
            &[
                "--yolo",
                "--assisted-approval",
                "--autopilot",
                "--trust-folder",
            ],
            Nothing,
            Widens,
        ),
        lost(&["--continue"], Nothing, Session),
        lost(&["-r", "--resume", "--connect"], Optional, Session),
        lost(&["--session-id"], One, Session),
        lost(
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
        lost(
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

const AGY_GRAMMAR: Grammar = Grammar {
    options: &[
        opt(
            &["-p", "--print", "--prompt"],
            One,
            Role::Prompt { headless: true },
        ),
        opt(
            &["-i", "--prompt-interactive"],
            One,
            Role::Prompt { headless: false },
        ),
        opt(&["--model"], One, Role::Model),
        opt(&["--mode"], One, Role::Mode(AGY_MODES)),
        lost(
            &["--sandbox", "--disable-slash-commands"],
            Nothing,
            Restricts,
        ),
        lost(&["--dangerously-skip-permissions"], Nothing, Widens),
        lost(&["--add-dir"], One, Widens),
        lost(&["-c", "--continue"], Nothing, Session),
        lost(&["--conversation", "-r", "--resume"], One, Session),
        lost(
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
        lost(&["--json-schema", "--log-file", "--project"], One, Other),
        lost(&["--settings"], One, Unknown),
        lost(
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

const OPENCODE_GRAMMAR: Grammar = Grammar {
    options: &[
        opt(&["--prompt"], One, Role::Prompt { headless: false }),
        opt(&["-m", "--model"], One, Role::Model),
        lost(&["--auto"], Nothing, Widens),
        lost(&["-c", "--continue", "--fork"], Nothing, Session),
        lost(&["-s", "--session"], One, Session),
        lost(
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
        lost(
            &["--standalone", "--thinking", "--archived", "--print-logs"],
            Nothing,
            Other,
        ),
        lost(&["-w", "--worktree"], Optional, Other),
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

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// What a target says when it has no way to ask for plan mode. Losing it lets the agent
/// change things it was only to plan.
fn no_plan_mode() -> Loss {
    Loss::new("plan mode", Restricts)
}

/// What a target says when it can only answer headless when given a prompt.
fn no_headless_without_prompt() -> Loss {
    Loss::new("headless mode without a prompt", Other)
}

pub(crate) struct Claude;
pub(crate) struct Codex;
pub(crate) struct Copilot;
pub(crate) struct Agy;
pub(crate) struct Opencode;

pub(crate) static CLAUDE: Claude = Claude;
pub(crate) static CODEX: Codex = Codex;
pub(crate) static COPILOT: Copilot = Copilot;
pub(crate) static AGY: Agy = Agy;
pub(crate) static OPENCODE: Opencode = Opencode;

impl ArgDialect for Claude {
    fn resumes(&self, args: &[String]) -> bool {
        CLAUDE_GRAMMAR.resumes(args)
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        CLAUDE_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut args = Vec::new();
        if intent.headless {
            args.extend(strings(&["-p"]));
        }
        if let Some(model) = model {
            args.extend(strings(&["--model", model]));
        }
        if intent.plan {
            args.extend(strings(&["--permission-mode", "plan"]));
        }
        // After `--`, a prompt that names a subcommand or starts with `-` stays a prompt.
        if let Some(prompt) = &intent.prompt {
            args.extend(strings(&["--", prompt]));
        }
        Translation {
            args,
            losses: Vec::new(),
        }
    }
}

impl ArgDialect for Codex {
    fn resumes(&self, args: &[String]) -> bool {
        CODEX_GRAMMAR.resumes(args)
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        CODEX_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut args = Vec::new();
        if intent.headless {
            args.extend(strings(&["exec"]));
        }
        if let Some(model) = model {
            args.extend(strings(&["--model", model]));
        }
        if let Some(prompt) = &intent.prompt {
            args.extend(strings(&["--", prompt]));
        }
        Translation {
            args,
            losses: intent.plan.then(no_plan_mode).into_iter().collect(),
        }
    }
}

impl ArgDialect for Copilot {
    fn resumes(&self, args: &[String]) -> bool {
        COPILOT_GRAMMAR.resumes(args)
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        COPILOT_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut written = Translation::default();
        if let Some(model) = model {
            written.args.extend(strings(&["--model", model]));
        }
        if intent.plan {
            written.args.extend(strings(&["--plan"]));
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
            None if intent.headless => written.losses.push(no_headless_without_prompt()),
            None => {}
        }
        written
    }
}

impl ArgDialect for Agy {
    fn resumes(&self, args: &[String]) -> bool {
        AGY_GRAMMAR.resumes(args)
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        AGY_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut written = Translation::default();
        if let Some(model) = model {
            written.args.extend(strings(&["--model", model]));
        }
        if intent.plan {
            written.args.extend(strings(&["--mode", "plan"]));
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
            None if intent.headless => written.losses.push(no_headless_without_prompt()),
            None => {}
        }
        written
    }
}

impl ArgDialect for Opencode {
    fn resumes(&self, args: &[String]) -> bool {
        OPENCODE_GRAMMAR.resumes(args)
    }

    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        OPENCODE_GRAMMAR.read(args)
    }

    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation {
        let mut written = Translation::default();
        if intent.headless {
            written.args.extend(strings(&["run"]));
        }
        match model {
            Some(model) if intent.headless => {
                written.args.extend(strings(&["--model", model]));
            }
            // Only `run` has an option for the model.
            Some(model) => written
                .losses
                .push(Loss::new(format!("model {model}"), LossKind::Model)),
            None => {}
        }
        if intent.plan {
            written.losses.push(no_plan_mode());
        }
        if let Some(prompt) = &intent.prompt {
            if intent.headless {
                if prompt.starts_with('-') {
                    written.args.extend(strings(&["--"]));
                }
                written.args.push(prompt.clone());
            } else {
                written.args.push(format!("--prompt={prompt}"));
            }
        }
        written
    }
}

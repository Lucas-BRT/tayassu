//! Reading the arguments of a CLI from a table of its options.

use super::{LaunchIntent, Loss, LossKind};

/// How many values follow an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Takes {
    Nothing,
    One,
    /// One, if the next argument is not an option.
    Optional,
    /// Every following argument up to the next option.
    Many,
}

/// What an option asks for.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Role {
    Headless,
    /// Its value is the prompt, answered headless or in the interface.
    Prompt {
        headless: bool,
    },
    Model,
    Plan,
    /// A mode: `plan` is carried over, and the others are lost as [`Modes`] says.
    Mode(Modes),
    Lost(LossKind),
    /// Lost, with what that does depending on the value.
    LostByValue(fn(&str) -> LossKind),
}

/// The modes of a CLI other than planning. One that is not listed is unknown.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Modes {
    /// What the CLI does anyway, so that nothing is lost with it.
    pub(crate) ordinary: &'static [&'static str],
    pub(crate) widens: &'static [&'static str],
    pub(crate) restricts: &'static [&'static str],
}

impl Modes {
    fn lost(self, mode: &str) -> Option<LossKind> {
        if self.ordinary.contains(&mode) {
            None
        } else if self.widens.contains(&mode) {
            Some(LossKind::Widens)
        } else if self.restricts.contains(&mode) {
            Some(LossKind::Restricts)
        } else {
            Some(LossKind::Unknown)
        }
    }
}

/// One option of a CLI under all its names.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Opt {
    pub(crate) names: &'static [&'static str],
    pub(crate) takes: Takes,
    pub(crate) role: Role,
}

impl Opt {
    pub(crate) const fn new(names: &'static [&'static str], takes: Takes, role: Role) -> Self {
        Self { names, takes, role }
    }

    /// An option that is never carried over.
    pub(crate) const fn lost(names: &'static [&'static str], takes: Takes, kind: LossKind) -> Self {
        Self::new(names, takes, Role::Lost(kind))
    }
}

/// What a word that is not an option or a value means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Words {
    /// The first one is the prompt.
    Prompt,
    /// All of them make up the prompt.
    Message,
    /// The CLI does not take its prompt this way.
    NotAPrompt,
}

/// The words and options of one CLI.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Grammar {
    pub(crate) options: &'static [Opt],
    pub(crate) words: Words,
    /// The subcommand that answers headless, with what words mean after it.
    pub(crate) headless_command: Option<(&'static [&'static str], Words)>,
    /// Subcommands that resume a conversation.
    pub(crate) session_commands: &'static [&'static str],
    /// Options that resume a conversation. Others about conversations, such as one
    /// naming a new one, are not here.
    pub(crate) resume_options: &'static [&'static str],
    /// Every other subcommand, whose arguments mean something of their own.
    pub(crate) commands: &'static [&'static str],
}

/// The state of one reading.
#[derive(Default)]
struct Reading {
    intent: LaunchIntent,
    losses: Vec<Loss>,
    /// A conversation is being resumed.
    resumes: bool,
    message: Vec<String>,
}

impl Reading {
    fn lose(&mut self, what: &[String], kind: LossKind) {
        self.losses.push(Loss::new(what.join(" "), kind));
    }

    fn prompt(&mut self, prompt: &str, typed: &[String]) {
        if self.intent.prompt.is_some() {
            self.lose(typed, LossKind::Other);
        } else {
            self.intent.prompt = Some(prompt.to_owned());
        }
    }

    fn apply(&mut self, role: Role, value: &str, typed: &[String]) {
        match role {
            Role::Headless => self.intent.headless = true,
            Role::Prompt { headless } => {
                self.intent.headless |= headless;
                self.prompt(value, typed);
            }
            Role::Model => self.intent.model = Some(value.to_owned()),
            Role::Plan => self.intent.plan = true,
            Role::Mode(modes) => {
                if value == "plan" {
                    self.intent.plan = true;
                } else if let Some(kind) = modes.lost(value) {
                    self.lose(typed, kind);
                }
            }
            Role::Lost(kind) => self.lose(typed, kind),
            Role::LostByValue(classify) => self.lose(typed, classify(value)),
        }
    }
}

impl Grammar {
    pub(crate) fn read(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>) {
        let reading = self.walk(args);
        (reading.intent, reading.losses)
    }

    /// Whether `args` resume a conversation.
    pub(crate) fn resumes(&self, args: &[String]) -> bool {
        self.walk(args).resumes
    }

    fn walk(&self, args: &[String]) -> Reading {
        let mut reading = Reading::default();
        let mut words = self.words;
        // A subcommand can only come before every other word.
        let mut may_name_a_command = true;
        let mut options_end = false;
        let mut at = 0;
        while at < args.len() {
            let arg = &args[at];
            if !options_end && arg == "--" {
                options_end = true;
                may_name_a_command = false;
                at += 1;
                continue;
            }
            if !options_end && arg.len() > 1 && arg.starts_with('-') {
                at += self.read_option(&mut reading, &args[at..]);
                continue;
            }
            if may_name_a_command {
                if let Some((names, after)) = self.headless_command
                    && names.contains(&arg.as_str())
                    && !reading.intent.headless
                {
                    reading.intent.headless = true;
                    words = after;
                    at += 1;
                    // What follows it can still be one of its own subcommands.
                    continue;
                }
                let session = self.session_commands.contains(&arg.as_str());
                if session || self.commands.contains(&arg.as_str()) {
                    reading.resumes |= session;
                    let kind = if session {
                        LossKind::Session
                    } else {
                        LossKind::Other
                    };
                    reading.lose(&args[at..], kind);
                    break;
                }
                may_name_a_command = false;
            }
            let typed = std::slice::from_ref(arg);
            match words {
                Words::Prompt => reading.prompt(arg, typed),
                Words::Message => reading.message.push(arg.clone()),
                Words::NotAPrompt => reading.lose(typed, LossKind::Other),
            }
            at += 1;
        }
        if !reading.message.is_empty() {
            let message = reading.message.join(" ");
            reading.prompt(&message.clone(), &[message]);
        }
        reading
    }

    /// Reads the option `args` starts with; returns how many arguments it took.
    fn read_option(&self, reading: &mut Reading, args: &[String]) -> usize {
        let (name, inline) = match args[0].split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (args[0].as_str(), None),
        };
        let known = self
            .options
            .iter()
            .find(|option| option.names.contains(&name))
            .filter(|option| option.takes != Takes::Nothing || inline.is_none());
        let is_value = |arg: &String| !arg.starts_with('-');
        let Some(option) = known else {
            // A word after it may be its value, so it is not read as the prompt.
            let taken = 1 + usize::from(inline.is_none() && args.get(1).is_some_and(is_value));
            reading.lose(&args[..taken], LossKind::Unknown);
            return taken;
        };
        reading.resumes |= self.resume_options.contains(&name);
        let taken = 1 + match (option.takes, inline) {
            (Takes::Nothing, _) | (_, Some(_)) => 0,
            (Takes::One, None) => usize::from(args.len() > 1),
            (Takes::Optional, None) => usize::from(args.get(1).is_some_and(is_value)),
            (Takes::Many, None) => args[1..].iter().take_while(|arg| is_value(arg)).count(),
        };
        let value = inline.map_or_else(|| args[1..taken].join(" "), str::to_owned);
        if option.takes == Takes::One && inline.is_none() && taken == 1 {
            reading.lose(&args[..1], LossKind::Other);
        } else {
            reading.apply(option.role, &value, &args[..taken]);
        }
        taken
    }
}

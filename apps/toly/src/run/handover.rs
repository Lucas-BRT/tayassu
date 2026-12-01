//! What changes when a run moves to a CLI its arguments were not written for.

use crate::run::question;
use anyhow::Result;
use toly_core::{AccountId, ProviderKind};
use toly_providers::{LossKind, Translation, translate};
use toly_store::AppConfig;

/// Characters an argument may have and still be shown without quotes.
const PLAIN: &str = "-_./:=,@+";

/// The arguments of a run, rewritten for another provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Carried {
    /// The provider the arguments were written for.
    pub(crate) from: ProviderKind,
    pub(crate) to: ProviderKind,
    pub(crate) translation: Translation,
}

impl Carried {
    /// What `args`, written for `from`, become on `to`, naming models as `config`
    /// does; `None` when they pass as they are.
    pub(crate) fn between(
        config: &AppConfig,
        from: ProviderKind,
        to: ProviderKind,
        args: &[String],
    ) -> Option<Self> {
        (from != to && !args.is_empty()).then(|| Self {
            from,
            to,
            translation: translate(from, to, args, &|model| {
                config
                    .model_equivalent(from, model, to)
                    .map(ToString::to_string)
            }),
        })
    }

    /// The command the target would be started with, ready to read.
    pub(crate) fn command(&self) -> String {
        let mut words = vec![self.to.default_binary().to_owned()];
        words.extend(self.translation.args.iter().map(|arg| shown(arg)));
        words.join(" ")
    }

    /// One line for each thing left behind and what leaving it does.
    pub(crate) fn losses(&self) -> Vec<String> {
        let to = self.to;
        self.translation
            .losses
            .iter()
            .map(|loss| {
                let effect = match loss.kind {
                    LossKind::Restricts => "it held the agent back".to_owned(),
                    LossKind::Widens => format!("it allowed more; {to} keeps its own defaults"),
                    LossKind::Session => "a conversation stays with its provider".to_owned(),
                    LossKind::Model => format!("no model name is configured for {to}"),
                    LossKind::Unknown => {
                        "toly does not know it; it may have held the agent back".to_owned()
                    }
                    LossKind::Other => "not carried over".to_owned(),
                };
                format!("{}: {effect}", printable(&loss.what))
            })
            .collect()
    }

    /// Whether the target may be allowed to do more than was asked for.
    pub(crate) fn may_loosen(&self) -> bool {
        self.translation
            .losses
            .iter()
            .any(|loss| loss.kind.may_loosen())
    }

    /// Whether something is left behind, which the user has to accept.
    pub(crate) fn drops_something(&self) -> bool {
        !self.translation.losses.is_empty()
    }
}

/// `text` with its control characters written out, so that it cannot act on the
/// terminal or pose as a line of toly.
fn printable(text: &str) -> String {
    text.chars()
        .map(|letter| {
            if letter.is_control() {
                letter.escape_default().to_string()
            } else {
                letter.to_string()
            }
        })
        .collect()
}

/// `arg` quoted when a shell would not read it as one word.
fn shown(arg: &str) -> String {
    let arg = printable(arg);
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|letter| letter.is_alphanumeric() || PLAIN.contains(letter));
    if plain {
        arg
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// Whether to move a run to an account whose CLI cannot be given all it was asked.
#[derive(Debug, Clone)]
pub(crate) struct HandoverQuestion {
    pub(crate) account: AccountId,
    pub(crate) carried: Carried,
}

impl HandoverQuestion {
    fn text(&self) -> String {
        let Carried { from, to, .. } = &self.carried;
        let mut lines = vec![
            format!(
                "toly: '{}' runs {to}, and the arguments were written for {from}.",
                self.account
            ),
            "toly: not carried over:".to_owned(),
        ];
        lines.extend(
            self.carried
                .losses()
                .into_iter()
                .map(|loss| format!("toly:   {loss}")),
        );
        lines.push(format!("toly: it would run: {}", self.carried.command()));
        if self.carried.may_loosen() {
            lines.push(format!(
                "toly: WARNING: {to} may be allowed to do more than you asked."
            ));
        }
        lines.push("toly: go on anyway? Type y and press Enter [y/N] ".to_owned());
        lines.join("\n")
    }

    /// Asks on the terminal. Without one the run does not move.
    ///
    /// # Errors
    ///
    /// Returns an error if the terminal cannot be read or written.
    pub(crate) fn ask(&self) -> Result<bool> {
        question::ask(&self.text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `args` of Claude become on `to` without any model name.
    fn between(to: ProviderKind, args: &[String]) -> Option<Carried> {
        Carried::between(&AppConfig::default(), ProviderKind::Claude, to, args)
    }

    fn carried(args: &[&str]) -> Carried {
        let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
        between(ProviderKind::Codex, &args).expect("another CLI")
    }

    fn question(args: &[&str]) -> String {
        HandoverQuestion {
            account: "spare".parse().expect("id"),
            carried: carried(args),
        }
        .text()
    }

    #[test]
    fn the_question_shows_the_losses_the_command_and_the_warning() {
        let text = question(&["-p", "--disallowedTools=Bash", "--", "fix it"]);

        for line in [
            "'spare' runs codex, and the arguments were written for claude.",
            "--disallowedTools=Bash: it held the agent back",
            "it would run: codex exec -- 'fix it'",
            "WARNING: codex may be allowed to do more",
        ] {
            assert!(text.contains(line), "{text}");
        }
        let widening = question(&["--dangerously-skip-permissions"]);
        assert!(!widening.contains("WARNING"), "{widening}");
    }

    #[test]
    fn arguments_cannot_act_on_the_terminal_or_add_lines() {
        let text = question(&["--odd=\u{1b}[2J", "--", "a\ntoly: switch it's fine"]);

        assert!(!text.contains('\u{1b}'), "{text}");
        assert!(text.contains(r"'a\ntoly: switch it'\''s fine'"), "{text}");
    }

    #[test]
    fn a_configured_model_name_is_carried_and_shown() {
        let mut config = AppConfig::default();
        config.model_equivalents.push(
            [
                (ProviderKind::Claude, "opus".parse().expect("name")),
                (ProviderKind::Codex, "big".parse().expect("name")),
            ]
            .into(),
        );
        let args = ["--model".to_owned(), "opus".to_owned()];

        let carried = Carried::between(&config, ProviderKind::Claude, ProviderKind::Codex, &args)
            .expect("another CLI");

        assert!(!carried.drops_something(), "{carried:?}");
        assert_eq!(carried.command(), "codex --model big");
    }

    #[test]
    fn one_provider_or_no_arguments_need_no_handover() {
        let args = vec!["-p".to_owned()];
        assert_eq!(between(ProviderKind::Claude, &args), None);
        assert_eq!(between(ProviderKind::Codex, &[]), None);
        assert!(!carried(&["--", "hi"]).drops_something());
    }
}

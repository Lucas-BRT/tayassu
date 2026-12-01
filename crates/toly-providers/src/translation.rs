//! Carrying the arguments written for one CLI over to another.
//!
//! Meaning is translated, never text: the arguments become a [`LaunchIntent`], which the
//! target writes in its own options. Everything the intent cannot hold is reported as a
//! [`Loss`] and left out. The intent has no permission or sandbox field, so nothing that
//! widens what an agent may do is ever carried over.
//!
//! The option names come from `--help` of Claude Code 2.1.332, Codex CLI 0.172.0, GitHub
//! Copilot CLI 1.0.117, agy 1.5.20 and `OpenCode` 2.4.2.

pub(crate) mod parse;
#[cfg(test)]
mod tests;

use crate::AdapterRegistry;
use toly_core::{ModelBucket, ProviderKind};

/// What the arguments of a run ask for, in no CLI's words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchIntent {
    pub prompt: Option<String>,
    /// Answer and exit, without the interactive interface.
    pub headless: bool,
    /// Plan without changing anything.
    pub plan: bool,
    /// The model by the name the source gave it.
    pub model: Option<String>,
}

/// What leaving something out does to the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossKind {
    /// It held the agent back, so the target may be allowed to do more.
    Restricts,
    /// It let the agent do more. The target keeps its own defaults.
    Widens,
    /// It resumed or named a conversation, which stays with its provider.
    Session,
    /// A model with no configured name on the target.
    Model,
    /// An option toly does not know, which may have held the agent back.
    Unknown,
    /// Anything else the target is not given.
    Other,
}

impl LossKind {
    /// Whether the target may end up less restricted than the source.
    #[must_use]
    pub const fn may_loosen(self) -> bool {
        matches!(self, Self::Restricts | Self::Unknown)
    }
}

/// Something of the source arguments that the target is not given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loss {
    /// The arguments as typed, or the name of what they asked for.
    pub what: String,
    pub kind: LossKind,
}

impl Loss {
    pub(crate) fn new(what: impl Into<String>, kind: LossKind) -> Self {
        Self {
            what: what.into(),
            kind,
        }
    }

    /// For a target with no way to ask for plan mode. Losing it lets the agent change
    /// things it was only to plan.
    pub(crate) fn plan_mode() -> Self {
        Self::new("plan mode", LossKind::Restricts)
    }

    /// For a target that only answers headless when given a prompt.
    pub(crate) fn headless_without_prompt() -> Self {
        Self::new("headless mode without a prompt", LossKind::Other)
    }
}

/// Arguments to be written, from their words.
pub(crate) fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// The arguments for the target and what they do not carry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Translation {
    pub args: Vec<String>,
    pub losses: Vec<Loss>,
}

/// How a CLI words what a run asks for.
pub trait ArgDialect: Send + Sync {
    /// Whether `args` resume a conversation of this CLI.
    fn resumes(&self, args: &[String]) -> bool;

    /// Reads `args` as this CLI would.
    fn parse(&self, args: &[String]) -> (LaunchIntent, Vec<Loss>);

    /// Writes `intent` for this CLI, naming `model` if one is given.
    fn render(&self, intent: &LaunchIntent, model: Option<&str>) -> Translation;
}

/// The options taken to resume a conversation of a CLI toly does not know.
const COMMON_RESUME_FLAGS: &[&str] = &["-c", "--continue", "-r", "--resume", "--conversation"];

/// Whether `args`, written for `provider`, resume a conversation.
#[must_use]
pub fn resumes_conversation(provider: ProviderKind, args: &[String]) -> bool {
    if let Some(dialect) = AdapterRegistry.adapter_for(provider).arg_dialect() {
        return dialect.resumes(args);
    }
    args.iter().any(|arg| {
        let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        COMMON_RESUME_FLAGS.contains(&name)
    })
}

/// Whether `args`, written for `provider`, ask its CLI to answer headless without an
/// interactive interface. `false` for a provider without a known argument dialect.
#[must_use]
pub fn is_headless(provider: ProviderKind, args: &[String]) -> bool {
    AdapterRegistry
        .adapter_for(provider)
        .arg_dialect()
        .is_some_and(|dialect| dialect.parse(args).0.headless)
}

/// The model `args`, written for `provider`, ask its CLI to run, without any variant
/// after `#`. `None` if they name none, or for a CLI toly does not know.
#[must_use]
pub fn model_asked_for(provider: ProviderKind, args: &[String]) -> Option<ModelBucket> {
    let dialect = AdapterRegistry.adapter_for(provider).arg_dialect()?;
    let model = dialect.parse(args).0.model?;
    let name = model
        .split_once('#')
        .map_or(model.as_str(), |(name, _)| name);
    name.parse().ok()
}

/// Translates `args`, written for `from`, into arguments for `to`. Between accounts of
/// one provider they pass unchanged. `model_on_target` gives the name configured on the
/// target for a model of the source.
#[must_use]
pub fn translate(
    from: ProviderKind,
    to: ProviderKind,
    args: &[String],
    model_on_target: &dyn Fn(&str) -> Option<String>,
) -> Translation {
    if from == to || args.is_empty() {
        return Translation {
            args: args.to_vec(),
            losses: Vec::new(),
        };
    }
    let registry = AdapterRegistry;
    let (Some(source), Some(target)) = (
        registry.adapter_for(from).arg_dialect(),
        registry.adapter_for(to).arg_dialect(),
    ) else {
        // The arguments of a custom CLI mean whatever it says they mean.
        return Translation {
            args: Vec::new(),
            losses: vec![Loss::new(args.join(" "), LossKind::Unknown)],
        };
    };
    let (intent, mut losses) = source.parse(args);
    let model = intent.model.as_deref().and_then(model_on_target);
    if let (Some(name), None) = (&intent.model, &model) {
        losses.push(Loss::new(format!("model {name}"), LossKind::Model));
    }
    let mut written = target.render(&intent, model.as_deref());
    losses.append(&mut written.losses);
    Translation {
        args: written.args,
        losses,
    }
}

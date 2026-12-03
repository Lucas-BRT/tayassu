//! What is asked of one run.

use anyhow::{Context, Result};
use toly_core::{
    AccountId, AutocompactMode, ChainName, ModelBucket, ProviderKind, ResumeMode, SelectionPolicy,
};
use toly_providers::{AdapterRegistry, resume_arguments, resumes_conversation};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunRequest {
    pub(crate) account: Option<AccountId>,
    pub(crate) provider: Option<ProviderKind>,
    pub(crate) chain: Option<ChainName>,
    pub(crate) model: Option<ModelBucket>,
    pub(crate) policy: Option<SelectionPolicy>,
    pub(crate) autocompact: Option<AutocompactMode>,
    pub(crate) dry_run: bool,
    pub(crate) require_quota: bool,
    pub(crate) failover: bool,
    pub(crate) resume: Option<ResumeMode>,
    pub(crate) args: Vec<String>,
}

impl RunRequest {
    pub(in crate::run::routing) fn arguments_for(
        &self,
        provider: ProviderKind,
        bucket: &ModelBucket,
    ) -> Result<Vec<String>> {
        let mut args = if let Some(mode) = &self.resume {
            anyhow::ensure!(
                !resumes_conversation(provider, &self.args),
                "resume flag conflicts with provider resume arguments passed after --"
            );
            let mut prefix = resume_arguments(provider, mode)
                .with_context(|| format!("{provider} has no CLI resume command for this mode"))?;
            prefix.extend(self.args.iter().cloned());
            prefix
        } else {
            self.args.clone()
        };
        let adapter = AdapterRegistry.adapter_for(provider);
        let selected = adapter
            .launch_rules()
            .filter(|_| self.require_quota)
            .and_then(|rules| Some((rules, rules.model_for_bucket(bucket)?)));
        let Some((rules, model)) = selected else {
            return Ok(args);
        };
        anyhow::ensure!(
            !args.iter().any(|arg| arg == "-m"
                || arg == "--model"
                || arg.starts_with("--model=")
                || arg.starts_with("-m=")),
            "an explicit agent model conflicts with the model selected by --require-quota"
        );
        let index = rules.model_option_index(&args);
        args.splice(index..index, ["--model".to_owned(), model]);
        Ok(args)
    }
}

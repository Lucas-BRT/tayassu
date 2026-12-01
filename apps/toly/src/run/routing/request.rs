//! What is asked of one run.

use anyhow::Result;
use toly_core::{AccountId, ChainName, ModelBucket, ProviderKind, SelectionPolicy};
use toly_providers::AdapterRegistry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunRequest {
    pub(crate) account: Option<AccountId>,
    pub(crate) provider: Option<ProviderKind>,
    pub(crate) chain: Option<ChainName>,
    pub(crate) model: Option<ModelBucket>,
    pub(crate) policy: Option<SelectionPolicy>,
    pub(crate) dry_run: bool,
    pub(crate) require_quota: bool,
    pub(crate) failover: bool,
    pub(crate) args: Vec<String>,
}

impl RunRequest {
    pub(in crate::run::routing) fn arguments_for(
        &self,
        provider: ProviderKind,
        bucket: &ModelBucket,
    ) -> Result<Vec<String>> {
        let adapter = AdapterRegistry.adapter_for(provider);
        let selected = adapter
            .launch_rules()
            .filter(|_| self.require_quota)
            .and_then(|rules| Some((rules, rules.model_for_bucket(bucket)?)));
        let Some((rules, model)) = selected else {
            return Ok(self.args.clone());
        };
        anyhow::ensure!(
            !self.args.iter().any(|arg| arg == "-m"
                || arg == "--model"
                || arg.starts_with("--model=")
                || arg.starts_with("-m=")),
            "an explicit agent model conflicts with the model selected by --require-quota"
        );
        let mut args = self.args.clone();
        let index = rules.model_option_index(&args);
        args.splice(index..index, ["--model".to_owned(), model]);
        Ok(args)
    }
}

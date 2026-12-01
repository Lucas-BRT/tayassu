//! What uninstalling removes.

use crate::app::App;
use crate::integrations::artifacts::{
    BinaryFile, ManagedArtifact, ShellActivation, ShellCompletion, SystemdTimer, UserData,
};
use crate::integrations::systemd::DEFAULT_PROBE_INTERVAL;
use anyhow::Result;

/// What `toly uninstall` would remove.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UninstallPlan {
    pub(crate) removes: Vec<String>,
    /// What `--purge` would delete besides.
    pub(crate) purge_also: Vec<String>,
}

/// Everything `toly` installed, in the order it is removed. With `purge`, the user's data
/// comes last.
pub(crate) fn artifacts(purge: bool) -> Vec<Box<dyn ManagedArtifact>> {
    let mut items: Vec<Box<dyn ManagedArtifact>> = vec![
        Box::new(ShellActivation),
        Box::new(ShellCompletion),
        Box::new(SystemdTimer {
            interval: DEFAULT_PROBE_INTERVAL,
        }),
        Box::new(BinaryFile),
    ];
    if purge {
        items.push(Box::new(UserData));
    }
    items
}

/// What a run of the command would remove, without and then with `--purge`,
/// changing nothing.
pub(crate) fn plan(app: &App) -> Result<UninstallPlan> {
    let mut plan = UninstallPlan::default();
    let all = artifacts(true);
    let kept_data = artifacts(false).len();
    for (at, artifact) in all.iter().enumerate() {
        let list = if at < kept_data {
            &mut plan.removes
        } else {
            &mut plan.purge_also
        };
        for item in artifact.planned_removals(app)? {
            list.push(format!("{}: {item}", artifact.label()));
        }
    }
    Ok(plan)
}

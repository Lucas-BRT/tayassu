//! Carrying out what the account screens ask.

use crate::tui::accounts::{AccountChange, Removal};
use crate::tui::run::Interface;
use crate::tui::run::host::Host;
use crate::tui::run::screen::{Manage, import_notice};
use toly_core::{AccountId, ProviderKind};
use toly_store::RuntimeState;

impl Interface {
    pub(in crate::tui::run) fn manage(
        &mut self,
        host: &mut impl Host,
        state: &RuntimeState,
        change: Manage,
    ) {
        match change {
            Manage::Welcome(effect) => self.set_up(host, effect),
            Manage::Check => self.check(host),
            Manage::LoadMaintenance(start) => self.load_maintenance(host, start),
            Manage::ApplySetup(operation) => self.apply_setup(host, operation),
            Manage::SearchRelease => self.search_release(host),
            Manage::ReadUninstallPlan => match host.uninstall_plan() {
                Ok(plan) => self.maintenance.show_plan(plan),
                Err(error) => self
                    .maintenance
                    .set_notice(format!("Could not look: {error:#}")),
            },
            Manage::ReadPreferences => self.read_preferences(host),
            Manage::Prefer(change) => self.prefer(host, change),
            Manage::CalibrateAutocompact(preset) => self.calibrate_autocompact(host, preset),
            Manage::ReadRouting => self.read_routing(host, state),
            Manage::Route(change) => self.route(host, state, &change),
            Manage::SetEnabled(account, enabled) => self.set_enabled(host, &account, enabled),
            Manage::Edit(change) => self.edit(host, change),
            Manage::MeasureProfile(account) => self.measure_profile(host, &account),
            Manage::Remove(removal) => self.remove(host, &removal),
            Manage::PreviewAdd(provider, id) => {
                let preview = host.add_preview(provider, id.as_ref());
                self.accounts.set_add_preview(preview);
            }
            Manage::ReadImport => {
                self.accounts
                    .set_import_candidates(host.import_candidates());
            }
            Manage::Import(providers) => self.import(host, providers),
        }
    }

    fn import(&mut self, host: &mut impl Host, providers: Vec<ProviderKind>) {
        self.accounts.set_notice(match host.import(providers) {
            Ok(imported) => import_notice(&imported),
            Err(error) => format!("Could not import: {error:#}"),
        });
    }

    fn set_enabled(&mut self, host: &mut impl Host, account: &AccountId, enabled: bool) {
        self.accounts
            .set_notice(match host.set_enabled(account, enabled) {
                Ok(()) if enabled => format!("Enabled account '{account}'"),
                Ok(()) => format!("Disabled account '{account}'"),
                Err(error) => format!("Could not save: {error:#}"),
            });
    }

    fn measure_profile(&mut self, host: &impl Host, account: &AccountId) {
        if let Some(size) = host.profile_size(account) {
            self.accounts.set_profile_size(account, size);
        }
    }

    fn remove(&mut self, host: &mut impl Host, removal: &Removal) {
        let account = &removal.account;
        let result = host.remove_account(account, removal.purge);
        // Keep the selection when removal failed before unregistering the account.
        if !host.accounts().iter().any(|known| &known.id == account) {
            self.accounts.removed();
        }
        self.accounts.set_notice(match result {
            Ok(()) if removal.purge => {
                format!("Removed account '{account}' and deleted its profile folder")
            }
            Ok(()) => format!("Removed account '{account}', its profile folder is kept"),
            Err(error) => format!("Could not remove: {error:#}"),
        });
    }

    fn edit(&mut self, host: &mut impl Host, change: AccountChange) {
        let account = &change.account;
        let result = host.edit_account(account, change.label, change.priority);
        self.accounts.set_notice(match result {
            Ok(()) => format!("Updated account '{account}'"),
            Err(error) => format!("Could not save: {error:#}"),
        });
    }
}

use crate::app::{App, Execute};
use crate::integrations::artifacts::{ManagedArtifact, ShellActivation, SystemdTimer};
use crate::integrations::systemd::{Systemctl, SystemdUnits};
use crate::release::registry::{
    BIN_NAME, CHECKSUMS_ASSET_NAME, GitHubReleases, Release, ReleaseAsset, ReleaseSource,
    archive_name, asset_checksum_name, commits_match, current_build_commit, current_channel,
    current_target, current_version, extract_binary, is_cargo_install, replace_binary_atomically,
    verify_sha256,
};
use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
use std::env;
use std::io::Write;
use std::path::Path;
use toly_store::UpdateChannel;

/// Optional release archive mirror. GitHub still supplies release metadata and checksums.
const MIRROR_URL_ENV: &str = "TOLY_MIRROR_URL";

/// CLI value selector for `toly update --channel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ChannelArg {
    /// Tagged stable releases from `main`.
    Stable,
    /// Rolling preview builds from `develop`.
    #[value(alias = "dev")]
    Preview,
}

impl From<ChannelArg> for UpdateChannel {
    fn from(value: ChannelArg) -> Self {
        match value {
            ChannelArg::Stable => Self::Stable,
            ChannelArg::Preview => Self::Preview,
        }
    }
}

/// Update toly itself to the latest release (with mandatory SHA-256 verification).
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct Update {
    /// Check if a newer release is available without downloading or replacing the binary.
    #[arg(long)]
    check: bool,
    /// Install a specific release tag (e.g. `v0.2.0` or `preview`).
    #[arg(long)]
    version: Option<String>,
    /// Release channel to pull from (`stable` or `preview`; defaults to `config.toml`).
    #[arg(long, value_enum)]
    channel: Option<ChannelArg>,
    /// Shorthand for `--channel preview` (rolling builds from `develop`).
    #[arg(long, alias = "dev")]
    preview: bool,
    /// Include `SemVer` pre-release versions when resolving the latest release.
    #[arg(long)]
    pre: bool,
    /// Print what would be updated without modifying the binary.
    #[arg(long)]
    dry_run: bool,
}

impl Execute for Update {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let exe = env::current_exe().context("failed to resolve current toly binary")?;
        let source = GitHubReleases::new();
        self.run_with(&source, &exe, &Systemctl::default(), app, out)
    }
}

impl Update {
    fn run_with(
        &self,
        source: &dyn ReleaseSource,
        exe: &Path,
        systemctl: &Systemctl,
        app: &App,
        out: &mut dyn Write,
    ) -> Result<()> {
        let current = current_version()?;
        let channel = self.effective_channel(app);
        let release = self.resolve_release(source, channel)?;
        let label = release.display_label();
        let up_to_date = Self::is_already_up_to_date(&release, &current);

        if self.check {
            if up_to_date {
                writeln!(out, "toly {} is up to date.", env!("TOLY_DISPLAY_VERSION"))?;
            } else {
                writeln!(
                    out,
                    "Update available: {label} (current: {})",
                    env!("TOLY_DISPLAY_VERSION")
                )?;
            }
            return Ok(());
        }

        if self.version.is_none() && up_to_date {
            writeln!(
                out,
                "toly {} is already up to date.",
                env!("TOLY_DISPLAY_VERSION")
            )?;
            if !self.dry_run {
                let dir = SystemdTimer::systemd_dir(app)?;
                for line in SystemdUnits::repair_replaced_binary_in(&dir, exe, systemctl)? {
                    writeln!(out, "systemd: {line}")?;
                }
            }
            return Ok(());
        }

        if is_cargo_install(exe) && !self.dry_run {
            bail!(
                "binary at {} looks managed by Cargo; install via `install.sh` (into ~/.local/bin) for `toly update`, or update with `just install` / `cargo install --locked --git https://github.com/Lucas-BRT/toly`",
                exe.display()
            );
        }

        let target = current_target()?;
        let asset_name = archive_name(target);
        let archive_asset = release
            .assets
            .iter()
            .find(|a| a.name == asset_name)
            .with_context(|| format!("release {label} has no asset '{asset_name}'"))?;
        let per_asset_sums = asset_checksum_name(&asset_name);
        let sums_asset = release
            .assets
            .iter()
            .find(|a| a.name == per_asset_sums || a.name == CHECKSUMS_ASSET_NAME)
            .with_context(|| {
                format!(
                    "release {label} is missing '{per_asset_sums}' / '{CHECKSUMS_ASSET_NAME}'; refusing unverified update"
                )
            })?;

        if self.dry_run {
            writeln!(
                out,
                "[dry-run] would update {} from {} to {label} ({asset_name})",
                exe.display(),
                env!("TOLY_DISPLAY_VERSION")
            )?;
            return Ok(());
        }

        writeln!(out, "Downloading {label} ({asset_name})...")?;
        out.flush()?;
        let sums_bytes = source.download(&sums_asset.download_url)?;
        let sums_txt = String::from_utf8(sums_bytes).context("SHA256SUMS is not valid UTF-8")?;
        let channel = if release.tag.is_preview() {
            "preview"
        } else {
            "stable"
        };
        let archive_bytes = Self::download_archive(source, channel, archive_asset, &sums_txt)?;
        let binary_bytes = extract_binary(&archive_bytes, BIN_NAME)?;

        replace_binary_atomically(exe, &binary_bytes)?;
        writeln!(out, "Updated {} to {label}.", exe.display())?;

        // Refresh shell activation and any existing systemd units.
        if !ShellActivation.planned_removals(app)?.is_empty() {
            for line in ShellActivation.install(app)? {
                writeln!(out, "shell: {line}")?;
            }
        }
        // `current_exe()` now names the replaced file, so keep using the pre-update `exe`.
        let systemd_dir = SystemdTimer::systemd_dir(app)?;
        if !SystemdUnits::installed_in(&systemd_dir).is_empty() {
            for line in SystemdUnits::refresh_in(&systemd_dir, exe, systemctl)? {
                writeln!(out, "systemd: {line}")?;
            }
        }
        Ok(())
    }

    fn download_archive(
        source: &dyn ReleaseSource,
        channel: &str,
        asset: &ReleaseAsset,
        sums: &str,
    ) -> Result<Vec<u8>> {
        if let Ok(base) = env::var(MIRROR_URL_ENV) {
            let base = base.trim().trim_end_matches('/');
            if (base.starts_with("https://") || base.starts_with("http://"))
                && let Ok(bytes) =
                    source.download(&format!("{base}/releases/{channel}/{}", asset.name))
                && verify_sha256(&bytes, sums, &asset.name).is_ok()
            {
                return Ok(bytes);
            }
        }
        let bytes = source.download(&asset.download_url)?;
        verify_sha256(&bytes, sums, &asset.name)?;
        Ok(bytes)
    }

    /// The update of the dashboard: to the release the user was shown and confirmed.
    pub(crate) fn to(tag: String) -> Self {
        Self {
            check: false,
            version: Some(tag),
            channel: None,
            preview: false,
            pre: false,
            dry_run: false,
        }
    }

    fn effective_channel(&self, app: &App) -> UpdateChannel {
        if self.preview {
            UpdateChannel::Preview
        } else if let Some(channel) = self.channel {
            channel.into()
        } else {
            app.config.update_channel
        }
    }

    fn resolve_release(
        &self,
        source: &dyn ReleaseSource,
        channel: UpdateChannel,
    ) -> Result<Release> {
        if let Some(tag) = &self.version {
            return source.by_tag(tag);
        }
        match channel {
            UpdateChannel::Preview => source.latest_preview(),
            UpdateChannel::Stable => source.latest(self.pre),
        }
    }

    fn is_already_up_to_date(release: &Release, current: &semver::Version) -> bool {
        if release.tag.is_preview() {
            return current_channel() == UpdateChannel::Preview
                && current_build_commit()
                    .zip(release.commit_sha())
                    .is_some_and(|(cur, remote)| commits_match(cur, &remote));
        }
        if current_channel() == UpdateChannel::Preview {
            return false;
        }
        release.tag.version().is_some_and(|ver| ver <= current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::systemd::{SYSTEMD_SERVICE_NAME, SYSTEMD_TIMER_NAME};
    use crate::minutes::Minutes;
    use crate::ops::release::check_latest;
    use crate::release::registry::MockReleaseSource;
    use crate::release::registry::ReleaseAsset;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use toly_store::XdgPaths;

    struct FakeReleaseRegistry {
        releases: Vec<Release>,
        blobs: HashMap<String, Vec<u8>>,
    }

    impl ReleaseSource for FakeReleaseRegistry {
        fn fetch_releases(&self) -> Result<Vec<Release>> {
            Ok(self.releases.clone())
        }
        fn download(&self, url: &str) -> Result<Vec<u8>> {
            self.blobs
                .get(url)
                .cloned()
                .with_context(|| format!("missing fake blob {url}"))
        }
    }

    #[test]
    fn the_newest_release_is_compared_with_the_running_version() {
        let newer = check_latest(&fake_registry()).expect("check");

        assert_eq!(newer.latest, "v99.0.0");
        assert!(newer.is_newer);
    }

    #[test]
    fn checksum_mismatch_preserves_installed_binary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("toly");
        fs::write(&exe, b"original").expect("write original");
        let asset = archive_name(current_target().expect("target"));
        let release = Release {
            tag: "v99.0.0".parse().expect("tag"),
            prerelease: false,
            target_commitish: None,
            body: None,
            assets: vec![
                ReleaseAsset {
                    name: asset.clone(),
                    download_url: "archive".to_owned(),
                },
                ReleaseAsset {
                    name: CHECKSUMS_ASSET_NAME.to_owned(),
                    download_url: "sums".to_owned(),
                },
            ],
        };
        let mut source = MockReleaseSource::new();
        source
            .expect_latest()
            .with(mockall::predicate::eq(false))
            .times(1)
            .return_once(move |_| Ok(release));
        let sums = format!("{}  {asset}\n", "0".repeat(64));
        source
            .expect_download()
            .with(mockall::predicate::eq("sums"))
            .times(1)
            .return_once(move |_| Ok(sums.into_bytes()));
        source
            .expect_download()
            .with(mockall::predicate::eq("archive"))
            .times(1)
            .return_once(|_| Ok(b"bad archive".to_vec()));
        let app = App {
            paths: XdgPaths::under(dir.path()),
            config: toly_store::AppConfig::default(),
            state: toly_store::RuntimeState::default(),
        };
        let cmd = Update {
            check: false,
            version: None,
            channel: None,
            preview: false,
            pre: false,
            dry_run: false,
        };
        let error = cmd
            .run_with(&source, &exe, &unused_systemctl(), &app, &mut Vec::new())
            .expect_err("reject invalid checksum");
        assert!(error.to_string().contains("checksum"));
        assert_eq!(fs::read(exe).expect("read original"), b"original");
    }

    /// Payload of the fake release binary.
    const NEW_BINARY: &[u8] = b"new-binary-v99";

    /// Interval a user chose instead of the default, in minutes.
    const CUSTOM_INTERVAL_MINUTES: Minutes = Minutes::declared(45);

    /// Executable mode of the fake `systemctl` script.
    const SCRIPT_MODE: u32 = 0o755;

    fn unused_systemctl() -> Systemctl {
        Systemctl::new("/nonexistent/systemctl".into())
    }

    /// A release `v99.0.0` whose archive contains [`NEW_BINARY`].
    fn fake_registry() -> FakeReleaseRegistry {
        let mut tar_gz = Vec::new();
        {
            let gz = GzEncoder::new(&mut tar_gz, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let new_bin = NEW_BINARY;
            let mut header = tar::Header::new_gnu();
            header.set_size(new_bin.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "toly", new_bin)
                .expect("append");
            builder.into_inner().expect("gz").finish().expect("finish");
        }
        let target = current_target().expect("target");
        let asset_name = archive_name(target);
        let hex = Sha256::digest(&tar_gz)
            .iter()
            .fold(String::new(), |mut acc, b| {
                use std::fmt::Write as _;
                let _ = write!(acc, "{b:02x}");
                acc
            });
        let sums = format!("{hex}  {asset_name}\n");

        FakeReleaseRegistry {
            releases: vec![Release {
                tag: "v99.0.0".parse().expect("tag"),
                prerelease: false,
                target_commitish: None,
                body: None,
                assets: vec![
                    ReleaseAsset {
                        name: asset_name.clone(),
                        download_url: "mem://archive".to_owned(),
                    },
                    ReleaseAsset {
                        name: CHECKSUMS_ASSET_NAME.to_owned(),
                        download_url: "mem://sums".to_owned(),
                    },
                ],
            }],
            blobs: HashMap::from([
                ("mem://archive".to_owned(), tar_gz),
                ("mem://sums".to_owned(), sums.into_bytes()),
            ]),
        }
    }

    #[test]
    fn verifies_checksum_and_replaces_binary_atomically() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("toly");
        fs::write(&exe, b"old-binary").expect("write old");
        let registry = fake_registry();

        let app = App {
            paths: XdgPaths::under(dir.path()),
            config: toly_store::AppConfig::default(),
            state: toly_store::RuntimeState::default(),
        };
        let cmd = Update {
            check: false,
            version: None,
            channel: None,
            preview: false,
            pre: false,
            dry_run: false,
        };
        let mut out = Vec::new();
        cmd.run_with(&registry, &exe, &unused_systemctl(), &app, &mut out)
            .expect("update");
        assert_eq!(fs::read(&exe).expect("read"), NEW_BINARY);
        assert!(String::from_utf8(out).expect("utf8").contains("v99.0.0"));
    }

    /// Outcome of a real update run over prepared unit files.
    struct UnitUpdate {
        _dir: tempfile::TempDir,
        exe: PathBuf,
        units_dir: PathBuf,
        report: String,
        systemctl_calls: String,
    }

    impl UnitUpdate {
        fn run(prepare: impl FnOnce(&Path, &Path)) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let exe = dir.path().join("toly");
            fs::write(&exe, b"old-binary").expect("write old");
            let app = App {
                paths: XdgPaths::under(dir.path()),
                config: toly_store::AppConfig::default(),
                state: toly_store::RuntimeState::default(),
            };
            let units_dir = SystemdTimer::systemd_dir(&app).expect("unit dir");
            fs::create_dir_all(&units_dir).expect("create unit dir");
            prepare(&units_dir, &exe);
            let log = dir.path().join("systemctl.log");
            let fake = dir.path().join("systemctl");
            fs::write(
                &fake,
                format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display()),
            )
            .expect("write fake systemctl");
            fs::set_permissions(&fake, fs::Permissions::from_mode(SCRIPT_MODE)).expect("chmod");
            let cmd = Update {
                check: false,
                version: None,
                channel: None,
                preview: false,
                pre: false,
                dry_run: false,
            };
            let mut out = Vec::new();
            cmd.run_with(
                &fake_registry(),
                &exe,
                &Systemctl::new(fake),
                &app,
                &mut out,
            )
            .expect("update");
            Self {
                exe,
                units_dir,
                report: String::from_utf8(out).expect("utf8"),
                systemctl_calls: fs::read_to_string(log).unwrap_or_default(),
                _dir: dir,
            }
        }

        fn unit(&self, name: &str) -> String {
            fs::read_to_string(self.units_dir.join(name)).expect("read unit")
        }
    }

    #[test]
    fn update_keeps_installed_path_and_custom_interval_in_broken_units() {
        let updated = UnitUpdate::run(|units_dir, exe| {
            let broken = PathBuf::from(format!("{} (deleted)", exe.display()));
            SystemdUnits::new(broken, CUSTOM_INTERVAL_MINUTES)
                .install_to(units_dir)
                .expect("install units");
        });

        let (service, timer) =
            SystemdUnits::new(updated.exe.clone(), CUSTOM_INTERVAL_MINUTES).render();
        assert_eq!(updated.unit(SYSTEMD_SERVICE_NAME), service);
        assert_eq!(updated.unit(SYSTEMD_TIMER_NAME), timer);
        assert_eq!(
            updated.systemctl_calls,
            format!("--user daemon-reload\n--user try-restart {SYSTEMD_TIMER_NAME}\n")
        );
    }

    #[test]
    fn update_leaves_current_units_alone() {
        let updated = UnitUpdate::run(|units_dir, exe| {
            SystemdUnits::new(exe.to_path_buf(), CUSTOM_INTERVAL_MINUTES)
                .install_to(units_dir)
                .expect("install units");
        });

        assert!(
            updated
                .unit(SYSTEMD_TIMER_NAME)
                .contains("OnUnitActiveSec=45m")
        );
        assert!(!updated.report.contains("systemd:"), "{}", updated.report);
        assert_eq!(updated.systemctl_calls, "");
    }

    #[test]
    fn update_upgrades_a_legacy_timer_keeping_its_interval() {
        let updated = UnitUpdate::run(|units_dir, exe| {
            let units = SystemdUnits::new(exe.to_path_buf(), CUSTOM_INTERVAL_MINUTES);
            units.install_to(units_dir).expect("install units");
            let legacy = units.render().1.replace("OnActiveSec=", "OnBootSec=");
            fs::write(units_dir.join(SYSTEMD_TIMER_NAME), legacy).expect("legacy timer");
        });

        let (_, timer) = SystemdUnits::new(updated.exe.clone(), CUSTOM_INTERVAL_MINUTES).render();
        assert_eq!(updated.unit(SYSTEMD_TIMER_NAME), timer);
    }

    #[test]
    fn update_does_not_overwrite_hand_edited_or_unreadable_units() {
        /// A timer value toly never renders.
        const HAND_EDITED: &str = "[Timer]\nOnUnitActiveSec=1h\n";
        /// Bytes that cannot be read as a UTF-8 unit file.
        const NOT_UTF8: &[u8] = &[0xff, 0xfe];
        let edited = UnitUpdate::run(|units_dir, _| {
            fs::write(units_dir.join(SYSTEMD_TIMER_NAME), HAND_EDITED).expect("timer");
        });
        assert_eq!(edited.unit(SYSTEMD_TIMER_NAME), HAND_EDITED);
        assert!(
            edited.report.contains("kept hand-edited"),
            "{}",
            edited.report
        );

        let unreadable = UnitUpdate::run(|units_dir, _| {
            fs::write(units_dir.join(SYSTEMD_TIMER_NAME), NOT_UTF8).expect("timer");
        });
        assert_eq!(
            fs::read(unreadable.units_dir.join(SYSTEMD_TIMER_NAME)).expect("read"),
            NOT_UTF8
        );
        assert!(
            unreadable.report.contains("kept unreadable"),
            "{}",
            unreadable.report
        );
    }

    #[test]
    fn preview_channel_downloads_rolling_preview_release_and_verifies_checksum() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("toly");
        fs::write(&exe, b"old-binary").expect("write old");

        let base = fake_registry();
        let preview_release = Release {
            tag: "preview".parse().expect("preview tag"),
            prerelease: true,
            target_commitish: Some("develop".to_owned()),
            body: Some("commit: deadbeef12345678\n".to_owned()),
            assets: base.releases[0].assets.clone(),
        };
        let registry = FakeReleaseRegistry {
            releases: vec![base.releases[0].clone(), preview_release],
            blobs: base.blobs,
        };
        let app = App {
            paths: XdgPaths::under(dir.path()),
            config: toly_store::AppConfig::default(),
            state: toly_store::RuntimeState::default(),
        };
        let cmd = Update {
            check: false,
            version: None,
            channel: None,
            preview: true,
            pre: false,
            dry_run: false,
        };
        let mut out = Vec::new();
        cmd.run_with(&registry, &exe, &unused_systemctl(), &app, &mut out)
            .expect("preview update");
        assert_eq!(fs::read(&exe).expect("read"), NEW_BINARY);
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("preview (deadbee)"), "{text}");
    }
}

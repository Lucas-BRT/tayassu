//! Staged task management (`toly task`).

use crate::app::{App, Execute};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use clap::{Args, Subcommand};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use toly_core::{ApprovalGrant, TaskId, TaskState};
use toly_store::{TaskEvent, TaskSpec, TaskStore};

/// Manage staged agent tasks (`start`, `status`, `cancel`, `resume`, `rm`).
#[derive(Debug, Args)]
pub struct Task {
    #[command(subcommand)]
    action: TaskAction,
}

#[derive(Debug, Subcommand)]
enum TaskAction {
    /// Validate a task file and initialize (or preview with `--dry-run`) a staged task.
    Start(Start),
    /// Execute one stage of a `ready` task using the first eligible headless provider.
    Step(Step),
    /// Run stages continuously until completion, pause, approval, or failure.
    Run(Step),
    /// Show the status of one task or list all persisted tasks.
    Status(Status),
    /// Cancel a non-terminal task.
    Cancel(IdArg),
    /// Resume a paused or approval-waiting task.
    Resume(Resume),
    /// Delete a persisted task directory and its artifacts.
    Rm(IdArg),
}

#[derive(Debug, Args)]
struct Start {
    /// Path to the TOML task specification.
    file: PathBuf,
    /// Optional task identifier (defaults to a timestamped slug).
    #[arg(long)]
    id: Option<TaskId>,
    /// Validate the task file, accounts, and worktree without creating task state.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Debug, Args)]
struct Status {
    /// Optional task identifier; omit to list all tasks.
    id: Option<TaskId>,
}

#[derive(Debug, Args)]
struct Step {
    /// Task identifier.
    id: TaskId,
    /// Override worktree directory when `task.toml` uses a relative path.
    #[arg(long)]
    worktree: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct IdArg {
    /// Task identifier.
    id: TaskId,
}

#[derive(Debug, Args)]
struct Resume {
    /// Task identifier.
    id: TaskId,
    /// Grant the pending approval request shown in `status`.
    #[arg(long, conflicts_with = "deny")]
    approve: bool,
    /// Deny the pending approval request and pause the task.
    #[arg(long, conflicts_with = "approve")]
    deny: bool,
    /// Continue running the stage loop after resuming into `ready`.
    #[arg(long)]
    run: bool,
    /// Override worktree directory when `task.toml` uses a relative path.
    #[arg(long)]
    worktree: Option<PathBuf>,
}

impl Execute for Task {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let store = task_store(app);
        match self.action {
            TaskAction::Start(cmd) => start_task(app, &store, cmd, out),
            TaskAction::Step(cmd) => step_task(app, &store, &cmd, false, out),
            TaskAction::Run(cmd) => step_task(app, &store, &cmd, true, out),
            TaskAction::Status(cmd) => status_task(&store, cmd, out),
            TaskAction::Cancel(cmd) => cancel_task(&store, &cmd.id, out),
            TaskAction::Resume(cmd) => resume_task(app, &store, &cmd, out),
            TaskAction::Rm(cmd) => remove_task(&store, &cmd.id, out),
        }
    }
}

fn task_store(app: &App) -> TaskStore {
    let state_dir = app
        .paths
        .state_file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    TaskStore::new(state_dir)
}

fn start_task(app: &App, store: &TaskStore, cmd: Start, out: &mut dyn Write) -> Result<()> {
    let raw = fs::read_to_string(&cmd.file)
        .with_context(|| format!("failed to read task file '{}'", cmd.file.display()))?;
    let spec = TaskSpec::parse_str(&raw, &cmd.file)?;

    for id in &spec.routing.accounts {
        if app.config.find_account(id).is_none() {
            bail!("task account '{id}' is not configured in toly");
        }
    }

    let base_dir = cmd
        .file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let worktree_raw = if spec.worktree.is_absolute() {
        spec.worktree.clone()
    } else {
        base_dir.join(&spec.worktree)
    };
    let canonical_worktree = fs::canonicalize(&worktree_raw).with_context(|| {
        format!(
            "failed to resolve task worktree '{}'",
            worktree_raw.display()
        )
    })?;
    ensure_git_worktree(&canonical_worktree)?;

    let now = Utc::now();
    let task_id = match cmd.id {
        Some(id) => id,
        None => format!("task-{}", now.format("%Y%m%d-%H%M%S")).parse()?,
    };

    if cmd.dry_run {
        let accounts = spec
            .routing
            .accounts
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "task: {task_id} (dry-run)")?;
        writeln!(out, "worktree: {}", canonical_worktree.display())?;
        writeln!(out, "accounts: {accounts}")?;
        writeln!(
            out,
            "permissions: {:?} (network={})",
            spec.permissions.profile, spec.permissions.network
        )?;
        writeln!(
            out,
            "limits: stages={} attempts={} stage_timeout={}s total_timeout={}s",
            spec.limits.max_stages,
            spec.limits.max_attempts_per_stage,
            spec.limits.stage_timeout_secs,
            spec.limits.total_timeout_secs
        )?;
        writeln!(out, "checks: {}", spec.checks.len())?;
        for check in &spec.checks {
            writeln!(out, "  - {}: {}", check.name, check.command.join(" "))?;
        }
        return Ok(());
    }

    let _lock = store.acquire_worktree_lock(&canonical_worktree)?;
    let record = store.create_task(&task_id, &raw, &spec, now)?;
    writeln!(
        out,
        "{}: {} (stage {}/{})",
        record.id, record.state, record.stage, record.max_stages
    )?;
    Ok(())
}

fn step_task(
    app: &mut App,
    store: &TaskStore,
    cmd: &Step,
    loop_stages: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let spec = store.load_spec(&cmd.id)?;
    let raw_worktree = cmd.worktree.as_ref().unwrap_or(&spec.worktree);
    let canonical_worktree = fs::canonicalize(raw_worktree).with_context(|| {
        format!(
            "failed to resolve task worktree '{}'",
            raw_worktree.display()
        )
    })?;
    ensure_git_worktree(&canonical_worktree)?;
    if loop_stages {
        crate::task::run_task_loop(app, store, &cmd.id, &canonical_worktree, out)?;
    } else {
        crate::task::execute_single_stage(app, store, &cmd.id, &canonical_worktree, out)?;
    }
    Ok(())
}

fn status_task(store: &TaskStore, cmd: Status, out: &mut dyn Write) -> Result<()> {
    let Some(id) = cmd.id else {
        let tasks = store.list_tasks()?;
        if tasks.is_empty() {
            writeln!(out, "No tasks")?;
            return Ok(());
        }
        for task in tasks {
            writeln!(
                out,
                "{:<24} {:<18} stage {}/{}",
                task.id, task.state, task.stage, task.max_stages
            )?;
        }
        return Ok(());
    };

    let record = store.load_state(&id)?;
    let spec = store.load_spec(&id)?;
    writeln!(out, "task: {}", record.id)?;
    writeln!(out, "state: {}", record.state)?;
    writeln!(
        out,
        "stage: {}/{} (attempt {}/{})",
        record.stage, record.max_stages, record.attempt, record.max_attempts_per_stage
    )?;
    writeln!(out, "objective: {}", spec.objective)?;
    if let Some(reason) = record.pause_reason {
        writeln!(out, "pause_reason: {reason:?}")?;
    }
    if let Some(pending) = &record.pending_approval {
        writeln!(
            out,
            "pending_approval: kind={} target={}",
            pending.kind, pending.target
        )?;
    }
    if let Some(next_action) = &record.last_next_action {
        writeln!(out, "next_action: {next_action}")?;
    }
    Ok(())
}

fn cancel_task(store: &TaskStore, id: &TaskId, out: &mut dyn Write) -> Result<()> {
    let mut record = store.load_state(id)?;
    let now = Utc::now();
    record.cancel(now)?;
    store.save_state(&record)?;
    store.append_event(
        id,
        &TaskEvent {
            timestamp: now,
            state: record.state,
            stage: record.stage,
            attempt: record.attempt,
            event: "cancelled".to_owned(),
            detail: None,
        },
    )?;
    writeln!(out, "{}: {}", record.id, record.state)?;
    Ok(())
}

fn resume_task(app: &mut App, store: &TaskStore, cmd: &Resume, out: &mut dyn Write) -> Result<()> {
    let mut record = store.load_state(&cmd.id)?;
    let now = Utc::now();
    let event_name = match record.state {
        TaskState::AwaitingApproval => {
            if cmd.approve {
                let Some(pending) = record.pending_approval.clone() else {
                    bail!("task '{}' has no pending approval request", record.id);
                };
                record.grant_approval(
                    ApprovalGrant {
                        request: pending,
                        granted_at: now,
                        consumed: false,
                    },
                    now,
                )?;
                "approval_granted"
            } else if cmd.deny {
                record.deny_approval(now)?;
                "approval_denied"
            } else {
                bail!(
                    "task '{}' is awaiting approval; pass --approve or --deny",
                    record.id
                );
            }
        }
        TaskState::Paused => {
            record.resume_from_pause(now)?;
            "resumed"
        }
        other => bail!("task '{}' cannot be resumed from state {other}", record.id),
    };
    store.save_state(&record)?;
    store.append_event(
        &record.id,
        &TaskEvent {
            timestamp: now,
            state: record.state,
            stage: record.stage,
            attempt: record.attempt,
            event: event_name.to_owned(),
            detail: None,
        },
    )?;
    writeln!(
        out,
        "{}: {} (stage {}/{})",
        record.id, record.state, record.stage, record.max_stages
    )?;
    if cmd.run && record.state == TaskState::Ready {
        step_task(
            app,
            store,
            &Step {
                id: cmd.id.clone(),
                worktree: cmd.worktree.clone(),
            },
            true,
            out,
        )?;
    }
    Ok(())
}

fn remove_task(store: &TaskStore, id: &TaskId, out: &mut dyn Write) -> Result<()> {
    store.delete_task(id)?;
    writeln!(out, "removed task {id}")?;
    Ok(())
}

fn ensure_git_worktree(dir: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(dir)
        .output()
        .with_context(|| format!("failed to verify git worktree at '{}'", dir.display()))?;
    if !output.status.success() || String::from_utf8_lossy(&output.stdout).trim() != "true" {
        bail!("'{}' is not inside a git worktree", dir.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use tempfile::TempDir;
    use toly_core::{AccountConfig, ProviderKind, StageResult, StageStatus, WorktreeSnapshot};
    use toly_store::{AppConfig, RuntimeState, XdgPaths};

    fn test_app(root: &Path) -> App {
        let mut config = AppConfig::default();
        config.accounts.push(AccountConfig::new(
            "claude-work".parse().expect("id"),
            ProviderKind::Claude,
            "Claude Work".parse().expect("label"),
        ));
        let paths = XdgPaths {
            home_dir: root.to_path_buf(),
            config_file: root.join("config.toml"),
            state_file: root.join("state/state.json"),
            telemetry_file: root.join("state/telemetry.json"),
            profiles_dir: root.join("profiles"),
        };
        App {
            config,
            state: RuntimeState::default(),
            paths,
        }
    }

    fn init_git_repo(dir: &Path) {
        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir)
            .status()
            .expect("git init");
        assert!(status.success());
    }

    fn run_task(app: &mut App, action: TaskAction) -> String {
        let mut out = Vec::new();
        Task { action }.execute(app, &mut out).expect("execute");
        String::from_utf8(out).expect("utf8")
    }

    #[test]
    fn task_commands_cover_dry_run_create_status_resume_cancel_and_rm() {
        let dir = TempDir::new().expect("tempdir");
        let worktree = dir.path().join("repo");
        fs::create_dir_all(&worktree).expect("mkdir");
        init_git_repo(&worktree);

        let task_file = dir.path().join("task.toml");
        fs::write(
            &task_file,
            format!(
                r#"
version = 1
objective = "Add --json"
done_when = "Tests pass"
worktree = "{}"

[routing]
accounts = ["claude-work"]
"#,
                worktree.display()
            ),
        )
        .expect("write task");

        let mut app = test_app(dir.path());
        let id: TaskId = "demo-task".parse().expect("id");

        let dry_text = run_task(
            &mut app,
            TaskAction::Start(Start {
                file: task_file.clone(),
                id: Some(id.clone()),
                dry_run: true,
            }),
        );
        assert!(dry_text.contains("task: demo-task (dry-run)"));
        assert!(!task_store(&app).task_dir(&id).exists());

        let started = run_task(
            &mut app,
            TaskAction::Start(Start {
                file: task_file,
                id: Some(id.clone()),
                dry_run: false,
            }),
        );
        assert!(started.contains("demo-task: ready"));

        // Drive state to AwaitingApproval, then test `resume --approve`.
        let store = task_store(&app);
        let mut record = store.load_state(&id).expect("load");
        let now = Utc::now();
        record
            .start_attempt(WorktreeSnapshot::default(), now)
            .expect("start attempt");
        record
            .complete_stage_reply(
                StageResult {
                    schema_version: toly_core::STAGE_RESULT_SCHEMA_VERSION,
                    status: StageStatus::NeedsUser,
                    summary: "Need approval".to_owned(),
                    next_action: "push".to_owned(),
                    approval_request: Some(toly_core::ApprovalRequest {
                        kind: "push".to_owned(),
                        target: "origin".to_owned(),
                        parameters: std::collections::BTreeMap::new(),
                    }),
                    handoff: toly_core::Handoff::default(),
                },
                WorktreeSnapshot::default(),
                now,
            )
            .expect("needs user");
        store.save_state(&record).expect("save");

        let status = run_task(
            &mut app,
            TaskAction::Status(Status {
                id: Some(id.clone()),
            }),
        );
        assert!(status.contains("pending_approval: kind=push target=origin"));

        let resumed = run_task(
            &mut app,
            TaskAction::Resume(Resume {
                id: id.clone(),
                approve: true,
                deny: false,
                run: false,
                worktree: None,
            }),
        );
        assert!(resumed.contains("demo-task: ready (stage 2/6)"));

        let cancelled = run_task(&mut app, TaskAction::Cancel(IdArg { id: id.clone() }));
        assert!(cancelled.contains("demo-task: cancelled"));

        let removed = run_task(&mut app, TaskAction::Rm(IdArg { id: id.clone() }));
        assert!(removed.contains("removed task demo-task"));
        assert!(!store.task_dir(&id).exists());
    }

    #[cfg(unix)]
    #[test]
    fn step_executes_fake_claude_stage_and_passes_checks() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().expect("tempdir");
        let worktree = dir.path().join("repo");
        fs::create_dir_all(&worktree).expect("mkdir");
        init_git_repo(&worktree);

        let fake_bin = dir.path().join("fake-claude.sh");
        fs::write(
            &fake_bin,
            "#!/bin/sh\nprintf '%s\\n' '{\"schema_version\":1,\"status\":\"done\",\"summary\":\"ok\",\"next_action\":\"done\",\"approval_request\":null,\"handoff\":{}}'\n",
        )
        .expect("write fake bin");
        let mut perms = fs::metadata(&fake_bin).expect("meta").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_bin, perms).expect("chmod");

        let mut app = test_app(dir.path());
        app.config.accounts[0].binary_override = Some(fake_bin.display().to_string());
        app.config
            .save_atomic(&app.paths.config_file)
            .expect("save config");
        app.state
            .save_atomic(&app.paths.state_file)
            .expect("save state");

        let task_file = dir.path().join("task.toml");
        fs::write(
            &task_file,
            format!(
                r#"
version = 1
objective = "Verify stage 1"
done_when = "Check passes"
worktree = "{}"

[routing]
accounts = ["claude-work"]

[[checks]]
name = "ok-check"
command = ["sh", "-c", "true"]
"#,
                worktree.display()
            ),
        )
        .expect("write task");

        let id: TaskId = "stage-task".parse().expect("id");
        run_task(
            &mut app,
            TaskAction::Start(Start {
                file: task_file,
                id: Some(id.clone()),
                dry_run: false,
            }),
        );
        let stepped = run_task(
            &mut app,
            TaskAction::Step(Step {
                id: id.clone(),
                worktree: Some(worktree),
            }),
        );
        assert!(stepped.contains("stage-task: completed"));

        let store = task_store(&app);
        assert_eq!(
            store.load_state(&id).expect("state").state,
            TaskState::Completed
        );
        let stage_dir = store.task_dir(&id).join("stages/1");
        assert!(stage_dir.join("prompt.txt").exists());
        assert!(stage_dir.join("stdout.txt").exists());
        assert!(stage_dir.join("result.json").exists());
    }

    #[cfg(unix)]
    fn write_executable_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, body).expect("write script");
        let mut perms = fs::metadata(path).expect("meta").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms).expect("chmod");
    }

    #[cfg(unix)]
    #[test]
    fn claude_to_codex_handoff_recovers_after_partial_edit_rate_limit() {
        let dir = TempDir::new().expect("tempdir");
        let worktree = dir.path().join("repo");
        fs::create_dir_all(&worktree).expect("mkdir");
        init_git_repo(&worktree);

        // Stage 1 fake Claude: writes a partial edit, then hits HTTP 429 rate limit.
        let fake_claude = dir.path().join("fake-claude.sh");
        write_executable_script(
            &fake_claude,
            &format!(
                "#!/bin/sh\nprintf 'partial work\\n' > '{}/partial.txt'\nprintf 'Error: HTTP 429 rate limit exceeded\\n' >&2\nexit 1\n",
                worktree.display()
            ),
        );

        // Stage 1 retry fake Codex: emits JSONL agent_message completing the task.
        let fake_codex = dir.path().join("fake-codex.sh");
        write_executable_script(
            &fake_codex,
            "#!/bin/sh\nprintf '%s\\n' '{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"{\\\"schema_version\\\":1,\\\"status\\\":\\\"done\\\",\\\"summary\\\":\\\"continued from partial\\\",\\\"next_action\\\":\\\"done\\\",\\\"approval_request\\\":null,\\\"handoff\\\":{}}\"}}'\n",
        );

        let mut app = test_app(dir.path());
        app.config.accounts[0].binary_override = Some(fake_claude.display().to_string());
        let mut codex_acc = AccountConfig::new(
            "codex-work".parse().expect("id"),
            ProviderKind::Codex,
            "Codex Work".parse().expect("label"),
        );
        codex_acc.binary_override = Some(fake_codex.display().to_string());
        app.config.accounts.push(codex_acc);
        app.config
            .save_atomic(&app.paths.config_file)
            .expect("save config");
        app.state
            .save_atomic(&app.paths.state_file)
            .expect("save state");

        let task_file = dir.path().join("task.toml");
        fs::write(
            &task_file,
            format!(
                r#"
version = 1
objective = "Finish edit across providers"
done_when = "Check passes"
worktree = "{}"

[routing]
accounts = ["claude-work", "codex-work"]

[permissions]
profile = "workspace-write"
network = false

[[checks]]
name = "ok-check"
command = ["sh", "-c", "true"]
"#,
                worktree.display()
            ),
        )
        .expect("write task");

        let id: TaskId = "handoff-task".parse().expect("id");
        run_task(
            &mut app,
            TaskAction::Start(Start {
                file: task_file,
                id: Some(id.clone()),
                dry_run: false,
            }),
        );

        // Attempt 1 on claude-work hits 429 after creating partial.txt -> Ready + partial_changes_pending.
        let first = run_task(
            &mut app,
            TaskAction::Step(Step {
                id: id.clone(),
                worktree: Some(worktree.clone()),
            }),
        );
        assert!(first.contains("handoff-task: ready"));
        let store = task_store(&app);
        let mid_state = store.load_state(&id).expect("mid state");
        assert!(mid_state.partial_changes_pending);

        // Attempt 2 automatically switches to codex-work and sees partial.txt warning in prompt.txt.
        let second = run_task(
            &mut app,
            TaskAction::Step(Step {
                id: id.clone(),
                worktree: Some(worktree),
            }),
        );
        assert!(second.contains("handoff-task: completed"));

        let prompt =
            fs::read_to_string(store.task_dir(&id).join("stages/1/prompt.txt")).expect("prompt");
        assert!(prompt.contains("partial worktree changes"));
        assert!(prompt.contains("partial.txt"));
        assert!(
            !store
                .load_state(&id)
                .expect("final")
                .partial_changes_pending
        );
    }

    #[cfg(unix)]
    #[test]
    fn multi_stage_loop_handles_continue_approval_check_repair_and_completion() {
        let dir = TempDir::new().expect("tempdir");
        let worktree = dir.path().join("repo");
        fs::create_dir_all(&worktree).expect("mkdir");
        init_git_repo(&worktree);

        let counter_file = dir.path().join("calls.txt");
        let fake_claude = dir.path().join("fake-claude-multi.sh");
        write_executable_script(
            &fake_claude,
            &format!(
                r#"#!/bin/sh
n=0
if [ -f "{c}" ]; then n=$(cat "{c}"); fi
n=$((n + 1))
printf '%s' "$n" > "{c}"
case "$n" in
  1)
    printf 'stage1\n' > "{w}/step1.txt"
    printf '%s\n' '{{"schema_version":1,"status":"continue","summary":"s1","next_action":"ask","approval_request":null,"handoff":{{}}}}'
    ;;
  2)
    printf 'stage2\n' > "{w}/step2.txt"
    printf '%s\n' '{{"schema_version":1,"status":"needs_user","summary":"s2","next_action":"finish","approval_request":{{"kind":"deploy","target":"staging"}},"handoff":{{}}}}'
    ;;
  3)
    printf 'stage3\n' > "{w}/step3.txt"
    printf '%s\n' '{{"schema_version":1,"status":"done","summary":"s3","next_action":"verify","approval_request":null,"handoff":{{}}}}'
    ;;
  *)
    printf 'ready\n' > "{w}/fixed.flag"
    printf '%s\n' '{{"schema_version":1,"status":"done","summary":"s4","next_action":"verify-again","approval_request":null,"handoff":{{}}}}'
    ;;
esac
"#,
                c = counter_file.display(),
                w = worktree.display()
            ),
        );

        let mut app = test_app(dir.path());
        app.config.accounts[0].binary_override = Some(fake_claude.display().to_string());
        app.config
            .save_atomic(&app.paths.config_file)
            .expect("save config");
        app.state
            .save_atomic(&app.paths.state_file)
            .expect("save state");

        let task_file = dir.path().join("task.toml");
        fs::write(
            &task_file,
            format!(
                r#"
version = 1
objective = "Multi-stage loop"
done_when = "fixed.flag exists"
worktree = "{}"

[routing]
accounts = ["claude-work"]

[[checks]]
name = "flag-check"
command = ["test", "-f", "fixed.flag"]
"#,
                worktree.display()
            ),
        )
        .expect("write task");

        let id: TaskId = "multi-task".parse().expect("id");
        run_task(
            &mut app,
            TaskAction::Start(Start {
                file: task_file,
                id: Some(id.clone()),
                dry_run: false,
            }),
        );

        let first_run = run_task(
            &mut app,
            TaskAction::Run(Step {
                id: id.clone(),
                worktree: Some(worktree.clone()),
            }),
        );
        assert!(first_run.contains("awaiting_approval"));

        let store = task_store(&app);
        assert_eq!(
            store.load_state(&id).expect("mid").state,
            TaskState::AwaitingApproval
        );

        // Resume with --approve --run: Stage 3 fails check (no fixed.flag), Stage 4 creates it -> Completed.
        let resumed = run_task(
            &mut app,
            TaskAction::Resume(Resume {
                id: id.clone(),
                approve: true,
                deny: false,
                run: true,
                worktree: Some(worktree),
            }),
        );
        assert!(resumed.contains("completed"));
        let final_record = store.load_state(&id).expect("final");
        assert_eq!(final_record.state, TaskState::Completed);
        assert_eq!(final_record.stage, 4);
    }

    #[cfg(unix)]
    #[test]
    fn loop_pauses_on_no_progress_and_stage_limit() {
        let dir = TempDir::new().expect("tempdir");
        let worktree = dir.path().join("repo");
        fs::create_dir_all(&worktree).expect("mkdir");
        init_git_repo(&worktree);

        let fake_noop = dir.path().join("fake-noop.sh");
        write_executable_script(
            &fake_noop,
            "#!/bin/sh\nprintf '%s\\n' '{\"schema_version\":1,\"status\":\"continue\",\"summary\":\"stuck\",\"next_action\":\"same-action\",\"approval_request\":null,\"handoff\":{}}'\n",
        );

        let mut app = test_app(dir.path());
        app.config.accounts[0].binary_override = Some(fake_noop.display().to_string());
        app.config
            .save_atomic(&app.paths.config_file)
            .expect("save config");
        app.state
            .save_atomic(&app.paths.state_file)
            .expect("save state");

        let task_file = dir.path().join("task-noprogress.toml");
        fs::write(
            &task_file,
            format!(
                r#"
version = 1
objective = "Detect no progress"
done_when = "Never"
worktree = "{}"

[routing]
accounts = ["claude-work"]
"#,
                worktree.display()
            ),
        )
        .expect("write task");

        let id: TaskId = "noprogress-task".parse().expect("id");
        run_task(
            &mut app,
            TaskAction::Start(Start {
                file: task_file,
                id: Some(id.clone()),
                dry_run: false,
            }),
        );
        run_task(
            &mut app,
            TaskAction::Run(Step {
                id: id.clone(),
                worktree: Some(worktree),
            }),
        );

        let record = task_store(&app).load_state(&id).expect("load");
        assert_eq!(record.state, TaskState::Paused);
        assert_eq!(
            record.pause_reason,
            Some(toly_core::PauseReason::NoProgress)
        );
    }
}

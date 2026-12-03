//! Pure domain model, handoff schema, and state transitions for `toly task`.

use crate::error::CoreError;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

/// Current schema version expected in every stage's structured JSON reply.
pub const STAGE_RESULT_SCHEMA_VERSION: u32 = 1;

/// Maximum length of a [`TaskId`].
pub const MAX_TASK_ID_LEN: usize = 64;

/// Maximum length of `summary` or `next_action` in [`StageResult`].
pub const MAX_STAGE_TEXT_LEN: usize = 2000;

/// Maximum items in any list field of [`Handoff`].
pub const MAX_HANDOFF_LIST_ITEMS: usize = 32;

/// Maximum length of any single string inside [`Handoff`].
pub const MAX_HANDOFF_ITEM_LEN: usize = 1000;

/// Maximum consecutive identical `next_action` steps without progress before pausing.
pub const NO_PROGRESS_REPEAT_LIMIT: u32 = 2;

/// Validated identifier for a persisted multi-stage task.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TaskId(String);

impl TaskId {
    /// Returns the underlying slug string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TaskId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for TaskId {
    type Err = CoreError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_TASK_ID_LEN {
            return Err(CoreError::InvalidTaskId {
                value: raw.to_owned(),
                reason: "must be 1..=64 ASCII characters",
            });
        }
        let mut chars = trimmed.chars();
        let first_ok = chars.next().is_some_and(|ch| ch.is_ascii_alphanumeric());
        let rest_ok = chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
        if !first_ok || !rest_ok {
            return Err(CoreError::InvalidTaskId {
                value: raw.to_owned(),
                reason: "must start with ASCII alphanumeric and contain only [-_a-zA-Z0-9]",
            });
        }
        Ok(Self(trimmed.to_owned()))
    }
}

impl TryFrom<String> for TaskId {
    type Error = CoreError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<TaskId> for String {
    fn from(value: TaskId) -> Self {
        value.0
    }
}

/// Lifecycle state of a staged task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Ready,
    Running,
    Verifying,
    AwaitingApproval,
    Recovering,
    Paused,
    Completed,
    Cancelled,
}

impl TaskState {
    /// Whether no further transitions are permitted.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }
}

impl fmt::Display for TaskState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Verifying => "verifying",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Recovering => "recovering",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        };
        formatter.write_str(label)
    }
}

/// Why a task paused and requires human action before resuming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    LimitsExhausted,
    NoProgress,
    NeedsReview,
    ApprovalDenied,
    RecoveryFailed,
}

/// What a stage reports in its structured reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    Continue,
    Done,
    NeedsUser,
}

/// Action requested by an agent that must be explicitly approved once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRequest {
    pub kind: String,
    pub target: String,
    #[serde(default, deserialize_with = "deserialize_approval_parameters")]
    pub parameters: BTreeMap<String, String>,
}

fn deserialize_approval_parameters<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pair {
        key: String,
        value: String,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Map(BTreeMap<String, String>),
        Pairs(Vec<Pair>),
    }

    match Repr::deserialize(deserializer)? {
        Repr::Map(map) => Ok(map),
        Repr::Pairs(pairs) => Ok(pairs.into_iter().map(|p| (p.key, p.value)).collect()),
    }
}

/// Single-use approval bound to the exact [`ApprovalRequest`] that was shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalGrant {
    pub request: ApprovalRequest,
    pub granted_at: DateTime<Utc>,
    #[serde(default)]
    pub consumed: bool,
}

impl ApprovalGrant {
    /// Returns `true` when this grant is unused and matches `request` exactly.
    #[must_use]
    pub fn matches_unused(&self, request: &ApprovalRequest) -> bool {
        !self.consumed && &self.request == request
    }
}

/// A verified claim cited in a stage handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedFact {
    pub fact: String,
    pub evidence: String,
}

/// A file modification reported by a stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileChange {
    pub path: String,
    pub what: String,
    pub verified: bool,
}

/// A check command outcome reported by a stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRun {
    pub command: String,
    pub outcome: String,
}

/// Provider-neutral structured handoff passed between stages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    #[serde(default)]
    pub decisions_and_constraints: Vec<String>,
    #[serde(default)]
    pub verified_facts: Vec<VerifiedFact>,
    #[serde(default)]
    pub unverified_assumptions: Vec<String>,
    #[serde(default)]
    pub changes: Vec<FileChange>,
    #[serde(default)]
    pub checks_run: Vec<CheckRun>,
    #[serde(default)]
    pub dead_ends: Vec<String>,
    #[serde(default)]
    pub retrieval_hints: Vec<String>,
}

impl Handoff {
    /// Validates list and string size limits so oversized replies fail cleanly.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::InvalidStageResult`] when any bound is exceeded.
    pub fn validate(&self) -> Result<(), TaskTransitionError> {
        check_string_list("decisions_and_constraints", &self.decisions_and_constraints)?;
        check_string_list("unverified_assumptions", &self.unverified_assumptions)?;
        check_string_list("dead_ends", &self.dead_ends)?;
        check_string_list("retrieval_hints", &self.retrieval_hints)?;

        check_len(
            "verified_facts",
            self.verified_facts.len(),
            MAX_HANDOFF_LIST_ITEMS,
        )?;
        for item in &self.verified_facts {
            check_text("verified_facts.fact", &item.fact, MAX_HANDOFF_ITEM_LEN)?;
            check_text(
                "verified_facts.evidence",
                &item.evidence,
                MAX_HANDOFF_ITEM_LEN,
            )?;
        }

        check_len("changes", self.changes.len(), MAX_HANDOFF_LIST_ITEMS)?;
        for item in &self.changes {
            check_text("changes.path", &item.path, MAX_HANDOFF_ITEM_LEN)?;
            check_text("changes.what", &item.what, MAX_HANDOFF_ITEM_LEN)?;
        }

        check_len("checks_run", self.checks_run.len(), MAX_HANDOFF_LIST_ITEMS)?;
        for item in &self.checks_run {
            check_text("checks_run.command", &item.command, MAX_HANDOFF_ITEM_LEN)?;
            check_text("checks_run.outcome", &item.outcome, MAX_HANDOFF_ITEM_LEN)?;
        }
        Ok(())
    }
}

/// Structured JSON reply required at the end of every stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageResult {
    pub schema_version: u32,
    pub status: StageStatus,
    pub summary: String,
    pub next_action: String,
    #[serde(default)]
    pub approval_request: Option<ApprovalRequest>,
    pub handoff: Handoff,
}

impl StageResult {
    /// Validates schema version, field bounds, and approval request consistency.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::InvalidStageResult`] when validation fails.
    pub fn validate(&self) -> Result<(), TaskTransitionError> {
        if self.schema_version != STAGE_RESULT_SCHEMA_VERSION {
            return Err(TaskTransitionError::InvalidStageResult(format!(
                "unsupported schema_version {} (expected {STAGE_RESULT_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        check_text("summary", &self.summary, MAX_STAGE_TEXT_LEN)?;
        check_text("next_action", &self.next_action, MAX_STAGE_TEXT_LEN)?;
        match (self.status, &self.approval_request) {
            (StageStatus::NeedsUser, None) => {
                return Err(TaskTransitionError::InvalidStageResult(
                    "needs_user status requires approval_request".to_owned(),
                ));
            }
            (StageStatus::Continue | StageStatus::Done, Some(_)) => {
                return Err(TaskTransitionError::InvalidStageResult(
                    "approval_request is only allowed with needs_user status".to_owned(),
                ));
            }
            _ => {}
        }
        self.handoff.validate()
    }
}

/// Observed git worktree state captured before and after an attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSnapshot {
    pub head: String,
    pub status_lines: Vec<String>,
    pub diff_digest: String,
}

impl WorktreeSnapshot {
    /// Returns `true` when the worktree changed compared to `before`.
    #[must_use]
    pub fn changed_since(&self, before: &Self) -> bool {
        self != before
    }
}

/// Outcome of running the task's verification checks after a `done` stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckOutcome {
    /// No `[[checks]]` were configured; human review is required before completion.
    NoneConfigured,
    /// All configured checks passed.
    AllPassed,
    /// One or more checks failed; digest/summary used for no-progress comparison.
    Failed { digest: String },
}

/// Errors returned by pure task state transitions.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskTransitionError {
    #[error("illegal task transition from {from} on {event}")]
    IllegalTransition {
        from: TaskState,
        event: &'static str,
    },
    #[error("invalid stage result: {0}")]
    InvalidStageResult(String),
    #[error("approval does not match pending request")]
    ApprovalMismatch,
}

/// Persisted state of a multi-stage task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: TaskId,
    pub state: TaskState,
    pub stage: u32,
    pub attempt: u32,
    pub max_stages: u32,
    pub max_attempts_per_stage: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<PauseReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_handoff: Option<Handoff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_approval: Option<ApprovalRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_approval: Option<ApprovalGrant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_next_action: Option<String>,
    #[serde(default)]
    pub same_action_streak: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_snapshot: Option<WorktreeSnapshot>,
    #[serde(default)]
    pub partial_changes_pending: bool,
    pub updated_at: DateTime<Utc>,
}

impl TaskRecord {
    /// Creates a new task in [`TaskState::Ready`] at stage 1.
    #[must_use]
    pub fn new(
        id: TaskId,
        max_stages: u32,
        max_attempts_per_stage: u32,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            state: TaskState::Ready,
            stage: 1,
            attempt: 0,
            max_stages,
            max_attempts_per_stage,
            pause_reason: None,
            last_handoff: None,
            pending_approval: None,
            granted_approval: None,
            last_next_action: None,
            same_action_streak: 0,
            last_check_digest: None,
            last_snapshot: None,
            partial_changes_pending: false,
            updated_at: now,
        }
    }

    /// Transitions `Ready -> Running`, consuming any matching single-use approval.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if not `Ready`.
    pub fn start_attempt(
        &mut self,
        snapshot: WorktreeSnapshot,
        now: DateTime<Utc>,
    ) -> Result<(), TaskTransitionError> {
        if self.state != TaskState::Ready {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "start_attempt",
            });
        }
        if let Some(grant) = self.granted_approval.as_mut() {
            grant.consumed = true;
        }
        self.state = TaskState::Running;
        self.attempt += 1;
        self.pause_reason = None;
        self.last_snapshot = Some(snapshot);
        self.updated_at = now;
        Ok(())
    }

    /// Transitions `Running -> Verifying | Ready | AwaitingApproval | Paused` on stage reply.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if not `Running`, or
    /// [`TaskTransitionError::InvalidStageResult`] if `result` fails validation.
    pub fn complete_stage_reply(
        &mut self,
        result: StageResult,
        after_snapshot: WorktreeSnapshot,
        now: DateTime<Utc>,
    ) -> Result<(), TaskTransitionError> {
        if self.state != TaskState::Running {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "complete_stage_reply",
            });
        }
        result.validate()?;

        let worktree_changed = self
            .last_snapshot
            .as_ref()
            .is_some_and(|before| after_snapshot.changed_since(before));
        self.last_snapshot = Some(after_snapshot);
        self.last_handoff = Some(result.handoff);
        self.partial_changes_pending = false;
        self.updated_at = now;

        if self.last_next_action.as_deref() == Some(result.next_action.as_str())
            && !worktree_changed
        {
            self.same_action_streak += 1;
        } else {
            self.last_next_action = Some(result.next_action);
            self.same_action_streak = 1;
        }

        if self.same_action_streak >= NO_PROGRESS_REPEAT_LIMIT {
            self.state = TaskState::Paused;
            self.pause_reason = Some(PauseReason::NoProgress);
            return Ok(());
        }

        match result.status {
            StageStatus::Done => {
                self.state = TaskState::Verifying;
            }
            StageStatus::NeedsUser => {
                self.pending_approval = result.approval_request;
                self.state = TaskState::AwaitingApproval;
            }
            StageStatus::Continue => {
                if self.stage >= self.max_stages {
                    self.state = TaskState::Paused;
                    self.pause_reason = Some(PauseReason::LimitsExhausted);
                } else {
                    self.stage += 1;
                    self.attempt = 0;
                    self.state = TaskState::Ready;
                }
            }
        }
        Ok(())
    }

    /// Transitions `Verifying -> Completed | Ready | Paused` based on check results.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if not `Verifying`.
    pub fn apply_checks(
        &mut self,
        outcome: CheckOutcome,
        now: DateTime<Utc>,
    ) -> Result<(), TaskTransitionError> {
        if self.state != TaskState::Verifying {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "apply_checks",
            });
        }
        self.updated_at = now;
        match outcome {
            CheckOutcome::AllPassed => {
                self.state = TaskState::Completed;
                self.pause_reason = None;
            }
            CheckOutcome::NoneConfigured => {
                self.state = TaskState::Paused;
                self.pause_reason = Some(PauseReason::NeedsReview);
            }
            CheckOutcome::Failed { digest } => {
                let same_check = self.last_check_digest.as_deref() == Some(digest.as_str());
                self.last_check_digest = Some(digest);
                if same_check && self.same_action_streak >= NO_PROGRESS_REPEAT_LIMIT {
                    self.state = TaskState::Paused;
                    self.pause_reason = Some(PauseReason::NoProgress);
                } else if self.stage >= self.max_stages {
                    self.state = TaskState::Paused;
                    self.pause_reason = Some(PauseReason::LimitsExhausted);
                } else {
                    self.stage += 1;
                    self.attempt = 0;
                    self.state = TaskState::Ready;
                }
            }
        }
        Ok(())
    }

    /// Transitions `Running -> Recovering` after a usage limit, crash, timeout, or bad reply.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if not `Running`.
    pub fn enter_recovery(
        &mut self,
        after_snapshot: WorktreeSnapshot,
        now: DateTime<Utc>,
    ) -> Result<(), TaskTransitionError> {
        if self.state != TaskState::Running {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "enter_recovery",
            });
        }
        let changed = self
            .last_snapshot
            .as_ref()
            .is_some_and(|before| after_snapshot.changed_since(before));
        self.partial_changes_pending |= changed;
        self.last_snapshot = Some(after_snapshot);
        self.state = TaskState::Recovering;
        self.updated_at = now;
        Ok(())
    }

    /// Transitions `Recovering -> Ready | Paused` depending on remaining attempt budget.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if not `Recovering`.
    pub fn finish_recovery(
        &mut self,
        can_retry: bool,
        now: DateTime<Utc>,
    ) -> Result<(), TaskTransitionError> {
        if self.state != TaskState::Recovering {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "finish_recovery",
            });
        }
        self.updated_at = now;
        if can_retry && self.attempt < self.max_attempts_per_stage {
            self.state = TaskState::Ready;
            self.pause_reason = None;
        } else {
            self.state = TaskState::Paused;
            self.pause_reason = Some(PauseReason::LimitsExhausted);
        }
        Ok(())
    }

    /// Grants a pending approval (`AwaitingApproval -> Ready`), validating exact request match.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if not `AwaitingApproval`, or
    /// [`TaskTransitionError::ApprovalMismatch`] if `grant` is consumed or does not match.
    pub fn grant_approval(
        &mut self,
        grant: ApprovalGrant,
        now: DateTime<Utc>,
    ) -> Result<(), TaskTransitionError> {
        if self.state != TaskState::AwaitingApproval {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "grant_approval",
            });
        }
        let Some(pending) = self.pending_approval.as_ref() else {
            return Err(TaskTransitionError::ApprovalMismatch);
        };
        if !grant.matches_unused(pending) {
            return Err(TaskTransitionError::ApprovalMismatch);
        }
        self.pending_approval = None;
        self.granted_approval = Some(grant);
        self.state = TaskState::Ready;
        self.stage += 1;
        self.attempt = 0;
        self.pause_reason = None;
        self.updated_at = now;
        Ok(())
    }

    /// Denies a pending approval (`AwaitingApproval -> Paused`).
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if not `AwaitingApproval`.
    pub fn deny_approval(&mut self, now: DateTime<Utc>) -> Result<(), TaskTransitionError> {
        if self.state != TaskState::AwaitingApproval {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "deny_approval",
            });
        }
        self.pending_approval = None;
        self.state = TaskState::Paused;
        self.pause_reason = Some(PauseReason::ApprovalDenied);
        self.updated_at = now;
        Ok(())
    }

    /// Resumes a paused task back to `Ready` after human intervention.
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if not `Paused`.
    pub fn resume_from_pause(&mut self, now: DateTime<Utc>) -> Result<(), TaskTransitionError> {
        if self.state != TaskState::Paused {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "resume_from_pause",
            });
        }
        self.state = TaskState::Ready;
        self.attempt = 0;
        self.same_action_streak = 0;
        self.pause_reason = None;
        self.updated_at = now;
        Ok(())
    }

    /// Cancels any non-terminal task (`* -> Cancelled`).
    ///
    /// # Errors
    ///
    /// Returns [`TaskTransitionError::IllegalTransition`] if already terminal.
    pub fn cancel(&mut self, now: DateTime<Utc>) -> Result<(), TaskTransitionError> {
        if self.state.is_terminal() {
            return Err(TaskTransitionError::IllegalTransition {
                from: self.state,
                event: "cancel",
            });
        }
        self.state = TaskState::Cancelled;
        self.updated_at = now;
        Ok(())
    }
}

fn check_len(field: &'static str, len: usize, max: usize) -> Result<(), TaskTransitionError> {
    if len > max {
        return Err(TaskTransitionError::InvalidStageResult(format!(
            "{field} exceeds maximum of {max} entries"
        )));
    }
    Ok(())
}

fn check_text(field: &'static str, value: &str, max: usize) -> Result<(), TaskTransitionError> {
    if value.len() > max {
        return Err(TaskTransitionError::InvalidStageResult(format!(
            "{field} exceeds maximum of {max} bytes"
        )));
    }
    Ok(())
}

fn check_string_list(field: &'static str, items: &[String]) -> Result<(), TaskTransitionError> {
    check_len(field, items.len(), MAX_HANDOFF_LIST_ITEMS)?;
    for item in items {
        check_text(field, item, MAX_HANDOFF_ITEM_LEN)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_handoff() -> Handoff {
        Handoff {
            decisions_and_constraints: vec!["Keep run unchanged".to_owned()],
            verified_facts: vec![VerifiedFact {
                fact: "tests pass".to_owned(),
                evidence: "cargo nextest".to_owned(),
            }],
            ..Handoff::default()
        }
    }

    fn stage_result(status: StageStatus, next_action: &str) -> StageResult {
        StageResult {
            schema_version: STAGE_RESULT_SCHEMA_VERSION,
            status,
            summary: "did work".to_owned(),
            next_action: next_action.to_owned(),
            approval_request: (status == StageStatus::NeedsUser).then(|| ApprovalRequest {
                kind: "push".to_owned(),
                target: "origin".to_owned(),
                parameters: BTreeMap::new(),
            }),
            handoff: sample_handoff(),
        }
    }

    #[test]
    fn task_id_rejects_traversal_and_empty_values() {
        assert!("task-1".parse::<TaskId>().is_ok());
        assert!("".parse::<TaskId>().is_err());
        assert!("../escape".parse::<TaskId>().is_err());
        assert!("-leading".parse::<TaskId>().is_err());
    }

    #[test]
    fn transitions_cover_happy_path_and_illegal_states() {
        let now = Utc::now();
        let mut task = TaskRecord::new("task-1".parse().expect("id"), 6, 2, now);
        assert_eq!(task.state, TaskState::Ready);

        // Illegal before Running.
        assert!(matches!(
            task.apply_checks(CheckOutcome::AllPassed, now),
            Err(TaskTransitionError::IllegalTransition {
                from: TaskState::Ready,
                ..
            })
        ));

        let snap1 = WorktreeSnapshot {
            head: "abc".to_owned(),
            status_lines: Vec::new(),
            diff_digest: "d1".to_owned(),
        };
        let snap2 = WorktreeSnapshot {
            head: "abc".to_owned(),
            status_lines: vec!["M src/lib.rs".to_owned()],
            diff_digest: "d2".to_owned(),
        };

        task.start_attempt(snap1, now).expect("start");
        assert_eq!(task.state, TaskState::Running);

        task.complete_stage_reply(stage_result(StageStatus::Done, "finish"), snap2, now)
            .expect("reply");
        assert_eq!(task.state, TaskState::Verifying);

        task.apply_checks(CheckOutcome::AllPassed, now)
            .expect("checks");
        assert_eq!(task.state, TaskState::Completed);

        // Terminal cannot be cancelled.
        assert!(task.cancel(now).is_err());
    }

    #[test]
    fn repeated_next_action_without_worktree_change_pauses_for_no_progress() {
        let now = Utc::now();
        let mut task = TaskRecord::new("task-2".parse().expect("id"), 6, 2, now);
        let snap = WorktreeSnapshot::default();

        task.start_attempt(snap.clone(), now).expect("s1");
        task.complete_stage_reply(
            stage_result(StageStatus::Continue, "edit foo"),
            snap.clone(),
            now,
        )
        .expect("r1");
        assert_eq!(task.state, TaskState::Ready);

        task.start_attempt(snap.clone(), now).expect("s2");
        task.complete_stage_reply(stage_result(StageStatus::Continue, "edit foo"), snap, now)
            .expect("r2");
        assert_eq!(task.state, TaskState::Paused);
        assert_eq!(task.pause_reason, Some(PauseReason::NoProgress));
    }

    #[test]
    fn stale_or_altered_approval_is_rejected() {
        let now = Utc::now();
        let mut task = TaskRecord::new("task-3".parse().expect("id"), 6, 2, now);
        let snap = WorktreeSnapshot::default();

        task.start_attempt(snap.clone(), now).expect("s1");
        task.complete_stage_reply(stage_result(StageStatus::NeedsUser, "push"), snap, now)
            .expect("r1");
        assert_eq!(task.state, TaskState::AwaitingApproval);

        let wrong = ApprovalGrant {
            request: ApprovalRequest {
                kind: "push".to_owned(),
                target: "upstream".to_owned(),
                parameters: BTreeMap::new(),
            },
            granted_at: now,
            consumed: false,
        };
        assert_eq!(
            task.grant_approval(wrong, now),
            Err(TaskTransitionError::ApprovalMismatch)
        );

        let already_used = ApprovalGrant {
            request: ApprovalRequest {
                kind: "push".to_owned(),
                target: "origin".to_owned(),
                parameters: BTreeMap::new(),
            },
            granted_at: now,
            consumed: true,
        };
        assert_eq!(
            task.grant_approval(already_used, now),
            Err(TaskTransitionError::ApprovalMismatch)
        );

        let valid = ApprovalGrant {
            request: ApprovalRequest {
                kind: "push".to_owned(),
                target: "origin".to_owned(),
                parameters: BTreeMap::new(),
            },
            granted_at: now,
            consumed: false,
        };
        task.grant_approval(valid, now).expect("valid approval");
        assert_eq!(task.state, TaskState::Ready);
        assert_eq!(task.stage, 2);
    }

    #[test]
    fn oversized_or_wrong_schema_stage_result_is_rejected() {
        let mut bad_schema = stage_result(StageStatus::Continue, "next");
        bad_schema.schema_version = 99;
        assert!(bad_schema.validate().is_err());

        let mut oversized = stage_result(StageStatus::Continue, "next");
        oversized.summary = "x".repeat(MAX_STAGE_TEXT_LEN + 1);
        assert!(oversized.validate().is_err());
    }
}

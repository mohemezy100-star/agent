use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid finding: {0}")]
    InvalidFinding(String),
    #[error("invalid workflow transition: {from:?} -> {to:?}")]
    InvalidTransition { from: WorkflowStage, to: WorkflowStage },
    #[error("policy denied operation: {0}")]
    PolicyDenied(String),
    #[error("diff budget exceeded: {0}")]
    DiffBudgetExceeded(String),
    #[error("context budget exceeded: {actual} bytes > {limit} bytes")]
    ContextBudgetExceeded { actual: usize, limit: usize },
    #[error("agent adapter failed: {0}")]
    Adapter(String),
    #[error("PR reporting failed: {0}")]
    Report(String),
    #[error("NDJSON encoding failed: {0}")]
    Serialization(#[from] serde_json::Error),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Finding {
    pub rule_id: String,
    pub severity: Severity,
    pub file: String,
    pub line_start: u64,
    pub line_end: u64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_hint: Option<String>,
}

impl Finding {
    pub fn validate(&self) -> Result<(), CoreError> {
        let path = self.file.as_str();
        let windows_drive = path.as_bytes().get(1) == Some(&b':')
            && path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
        let invalid_path = path.is_empty()
            || path.starts_with('/')
            || path.contains('\\')
            || windows_drive
            || path.chars().any(char::is_control)
            || path.split('/').any(|part| part.is_empty() || part == "." || part == "..");
        if invalid_path {
            return Err(CoreError::InvalidFinding(
                "file must be a normalized repository-relative path".into(),
            ));
        }
        let valid_rule_id = self.rule_id.split_once('-').is_some_and(|(prefix, suffix)| {
            let mut bytes = prefix.bytes();
            matches!(bytes.next(), Some(b'A'..=b'Z'))
                && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
                && suffix.len() >= 3
                && suffix.bytes().all(|byte| byte.is_ascii_digit())
        });
        if !valid_rule_id || self.message.trim().is_empty() {
            return Err(CoreError::InvalidFinding("rule_id or message is invalid".into()));
        }
        if self.line_start == 0 || self.line_end < self.line_start {
            return Err(CoreError::InvalidFinding(
                "line range must satisfy 1 <= line_start <= line_end".into(),
            ));
        }
        Ok(())
    }

    pub fn to_ndjson_line(&self) -> Result<String, CoreError> {
        self.validate()?;
        Ok(serde_json::to_string(self)?)
    }

    pub fn from_ndjson_line(line: &str) -> Result<Self, CoreError> {
        let finding: Self = serde_json::from_str(line)?;
        finding.validate()?;
        Ok(finding)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkflowStage {
    Initialized,
    CheckedOut,
    Ran,
    Gated,
    Reported,
    Rejected,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkflowState {
    stage: WorkflowStage,
}

impl WorkflowState {
    pub const fn new() -> Self {
        Self { stage: WorkflowStage::Initialized }
    }

    pub const fn stage(&self) -> WorkflowStage {
        self.stage
    }

    pub fn gate(&mut self, decision: Result<(), CoreError>) -> Result<(), CoreError> {
        if self.stage != WorkflowStage::Ran {
            return Err(CoreError::InvalidTransition { from: self.stage, to: WorkflowStage::Gated });
        }
        match decision {
            Ok(()) => {
                self.stage = WorkflowStage::Gated;
                Ok(())
            }
            Err(error) => {
                self.stage = WorkflowStage::Rejected;
                Err(error)
            }
        }
    }

    pub fn transition(&mut self, next: WorkflowStage) -> Result<(), CoreError> {
        let allowed = matches!(
            (self.stage, next),
            (WorkflowStage::Initialized, WorkflowStage::CheckedOut)
                | (WorkflowStage::CheckedOut, WorkflowStage::Ran)
                | (WorkflowStage::Gated, WorkflowStage::Reported)
                | (WorkflowStage::Initialized, WorkflowStage::Failed)
                | (WorkflowStage::CheckedOut, WorkflowStage::Failed)
                | (WorkflowStage::Ran, WorkflowStage::Failed)
                | (WorkflowStage::Gated, WorkflowStage::Failed)
        );
        if !allowed {
            return Err(CoreError::InvalidTransition { from: self.stage, to: next });
        }
        self.stage = next;
        Ok(())
    }
}

impl Default for WorkflowState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub struct CheckoutRequest {
    pub repo_root: PathBuf,
    pub worktree: PathBuf,
    pub base_ref: String,
}

#[derive(Clone, Debug)]
pub struct Checkout {
    pub root: PathBuf,
    pub base_sha: String,
    pub head_sha: String,
}

#[derive(Clone, Debug)]
pub struct CommandTemplate {
    pub program: String,
    pub args: Vec<String>,
    pub env_allowlist: Vec<String>,
    pub timeout_secs: u64,
}

#[derive(Clone, Debug, Default)]
pub struct DiffSummary {
    pub files_changed: u64,
    pub additions: u64,
    pub deletions: u64,
    pub patch_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct AgentRun {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub diff: DiffSummary,
}

#[derive(Clone, Debug)]
pub struct AgentContext {
    pub task: String,
    pub repository_context: String,
    pub prior_findings: Vec<Finding>,
}

#[derive(Clone, Copy, Debug)]
pub struct ContextBudget {
    pub max_bytes: usize,
}

#[derive(Clone, Debug)]
pub struct CompressedContext {
    pub content: String,
    pub original_bytes: usize,
    pub compressed_bytes: usize,
}

#[derive(Clone, Debug)]
pub struct GateContext {
    pub run: AgentRun,
    pub findings: Vec<Finding>,
}

#[derive(Clone, Debug)]
pub struct PrReport {
    pub title: String,
    pub body: String,
    pub head_sha: String,
    pub findings: Vec<Finding>,
}

#[derive(Clone, Debug)]
pub struct ReportReceipt {
    pub url: Option<String>,
}

pub trait AgentAdapter {
    fn checkout(&self, request: &CheckoutRequest) -> Result<Checkout, CoreError>;
    fn run(
        &self,
        checkout: &Checkout,
        command: &CommandTemplate,
        context: &CompressedContext,
    ) -> Result<AgentRun, CoreError>;
}

pub trait DiffBudget {
    fn check(&self, diff: &DiffSummary) -> Result<(), CoreError>;
}

pub trait PolicyGuard {
    fn check(&self, context: &GateContext) -> Result<(), CoreError>;
}

pub trait ContextCompressor {
    fn compress(
        &self,
        context: &AgentContext,
        budget: ContextBudget,
    ) -> Result<CompressedContext, CoreError>;
}

pub trait PrReporter {
    fn report(&self, report: &PrReport) -> Result<ReportReceipt, CoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(file: &str) -> Finding {
        Finding {
            rule_id: "ARCH-001".into(),
            severity: Severity::Error,
            file: file.into(),
            line_start: 1,
            line_end: 1,
            message: "missing path sandbox".into(),
            fix_hint: None,
        }
    }

    #[test]
    fn finding_round_trips_as_ndjson() {
        let original = finding("src/lib.rs");
        let encoded = original.to_ndjson_line();
        assert!(encoded.is_ok());
        let Ok(line) = encoded else { return };
        let decoded = Finding::from_ndjson_line(&line);
        assert_eq!(decoded.as_ref().ok(), Some(&original));
    }

    #[test]
    fn finding_rejects_parent_traversal() {
        assert!(finding("../secrets").validate().is_err());
    }

    #[test]
    fn workflow_rejects_skipped_stages() {
        let mut state = WorkflowState::new();
        assert!(state.transition(WorkflowStage::Reported).is_err());
        assert_eq!(state.stage(), WorkflowStage::Initialized);
    }

    #[test]
    fn workflow_rejects_failed_gate() {
        let mut state = WorkflowState::new();
        assert!(state.transition(WorkflowStage::CheckedOut).is_ok());
        assert!(state.transition(WorkflowStage::Ran).is_ok());
        assert!(state.gate(Err(CoreError::PolicyDenied("denied".into()))).is_err());
        assert_eq!(state.stage(), WorkflowStage::Rejected);
        assert!(state.transition(WorkflowStage::Reported).is_err());
    }

    #[test]
    fn workflow_requires_successful_gate_before_report() {
        let mut state = WorkflowState::new();
        assert!(state.transition(WorkflowStage::CheckedOut).is_ok());
        assert!(state.transition(WorkflowStage::Ran).is_ok());
        assert!(state.gate(Ok(())).is_ok());
        assert!(state.transition(WorkflowStage::Reported).is_ok());
        assert_eq!(state.stage(), WorkflowStage::Reported);
    }
}

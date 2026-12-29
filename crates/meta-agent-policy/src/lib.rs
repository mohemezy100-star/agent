mod crate_policy;
mod diff_gate;
mod report;
pub use report::{benchmark_report, CompressedContext, CompressionStats, CompressorConfig, ContextCompressor, PrReport, PrReporter, ReportInput};
pub mod guard;
pub use guard::{evaluate_policy_guard, ChangedFile, CommandPolicy, GuardInput, GuardReport, ScopedCommand, ToolInvocation};

pub use crate_policy::evaluate_crate_policy;
pub struct CratePolicy;
impl CratePolicy {
    pub fn evaluate(manifest: &std::path::Path, lock: &std::path::Path) -> Result<Vec<Finding>, PolicyError> {
        evaluate_crate_policy(manifest, lock)
    }
}
pub use diff_gate::{evaluate_diff, DiffInput};
pub struct DiffGate;
impl DiffGate {
    pub fn evaluate(input: &DiffInput<'_>) -> Result<Vec<Finding>, PolicyError> {
        evaluate_diff(input)
    }
}

use std::fmt::Write;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Finding {
    pub rule_id: &'static str,
    pub file: String,
    pub line_start: u64,
    pub line_end: u64,
    pub message: String,
    pub fix_hint: String,
}

impl Finding {
    pub fn to_ndjson(&self) -> String {
        let mut out = String::new();
        if write!(
            out,
            "{{\"rule_id\":\"{}\",\"severity\":\"error\",\"file\":\"{}\",\"line_start\":{},\"line_end\":{},\"message\":\"{}\",\"fix_hint\":\"{}\"}}",
            escape(self.rule_id),
            escape(&self.file),
            self.line_start,
            self.line_end,
            escape(&self.message),
            escape(&self.fix_hint)
        ).is_err() {
            return String::new();
        }
        out
    }
}

fn escape(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => {
                if write!(out, "\\u{:04x}", ch as u32).is_err() {
                    return String::new();
                }
            }
            ch => out.push(ch),
        }
    }
    out
}

#[derive(Debug)]
pub enum PolicyError {
    InvalidInput(String),
    Io(std::io::Error),
    Timeout,
}

impl std::fmt::Display for PolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidInput(message) => write!(f, "invalid input: {message}"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Timeout => write!(f, "diff evaluation exceeded its time budget"),
        }
    }
}

impl From<std::io::Error> for PolicyError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn exit_code(findings: &[Finding], error: bool) -> i32 {
    if error { 2 } else if findings.is_empty() { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS_DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,2 @@\n+fn alpha() {}\n+fn beta() {}\n";
    const VIOLATION_DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+std::mem::uninitialized();\n";

    #[test]
    fn fixture_exit_code_zero_pass() {
        let input = DiffInput { patch: PASS_DIFF, max_added_lines: 2000, max_files: 30, max_ms: 250 };
        let findings = evaluate_diff(&input);
        assert!(findings.is_ok());
        let code = match findings {
            Ok(items) => exit_code(&items, false),
            Err(_) => 2,
        };
        assert_eq!(code, 0);
    }

    #[test]
    fn fixture_exit_code_one_violation() {
        let input = DiffInput { patch: VIOLATION_DIFF, max_added_lines: 2000, max_files: 30, max_ms: 250 };
        let findings = evaluate_diff(&input);
        let code = match findings {
            Ok(items) => {
                assert!(!items.is_empty());
                exit_code(&items, false)
            }
            Err(_) => 2,
        };
        assert_eq!(code, 1);
    }


    #[test]
    fn fixture_detects_bloat_and_duplicate_blocks() {
        let duplicate = "diff --git a/src/a.rs b/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,2 @@\n+let alpha = beta + gamma + delta + epsilon + zeta + eta + theta + iota + kappa + lambda + mu + nu + xi + omicron + pi;\n+let alpha = beta + gamma + delta + epsilon + zeta + eta + theta + iota + kappa + lambda + mu + nu + xi + omicron + pi;\n";
        let input = DiffInput { patch: duplicate, max_added_lines: 1, max_files: 1, max_ms: 250 };
        let findings = evaluate_diff(&input);
        assert!(findings.as_ref().is_ok_and(|items| {
            items.iter().any(|item| item.rule_id == "DIFF-001")
                && items.iter().any(|item| item.rule_id == "DIFF-002")
        }));
    }

    #[test]
    fn fixture_exit_code_two_error() {
        assert_eq!(exit_code(&[], true), 2);
    }

    #[test]
    fn ndjson_escapes_control_characters() {
        let finding = Finding {
            rule_id: "DIFF-003",
            file: "src/a.rs".into(),
            line_start: 1,
            line_end: 1,
            message: "bad \"value\"".into(),
            fix_hint: "replace\\it".into(),
        };
        let line = finding.to_ndjson();
        assert!(line.contains("\\\"value\\\""));
        assert!(line.contains("replace\\\\it"));
    }
}

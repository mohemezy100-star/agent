use crate::{Finding, PolicyError};
use std::{fs, path::{Component, Path, PathBuf}};

#[derive(Clone, Debug)]
pub struct ChangedFile { pub path: PathBuf, pub content: String }
#[derive(Clone, Debug)]
pub struct ToolInvocation { pub scope: String, pub command: String, pub args: Vec<String> }
#[derive(Clone, Debug)]
pub struct ScopedCommand { pub scope: String, pub command: String, pub args_prefix: Vec<String> }
#[derive(Clone, Debug, Default)]
pub struct CommandPolicy { pub allow: Vec<ScopedCommand>, pub deny: Vec<ScopedCommand> }
#[derive(Clone, Debug)]
pub struct GuardInput<'a> {
    pub repository_root: &'a Path,
    pub changed_files: &'a [ChangedFile],
    pub agent_logs: &'a [String],
    pub env_var_names: &'a [String],
    pub tool_invocations: &'a [ToolInvocation],
    pub commands: &'a CommandPolicy,
}
#[derive(Clone, Debug, Default)]
pub struct GuardReport { pub findings: Vec<Finding>, pub redacted_logs: Vec<String> }

pub fn evaluate_policy_guard(input: &GuardInput<'_>) -> Result<GuardReport, PolicyError> {
    let root = fs::canonicalize(input.repository_root)?;
    if !root.is_dir() { return Err(PolicyError::InvalidInput("repository root is not a directory".into())); }
    let mut report = GuardReport::default();

    for (index, log) in input.agent_logs.iter().enumerate() {
        if contains_secret(log) {
            report.findings.push(make_finding("SEC-001", "<agent-log>", index as u64 + 1,
                "secret material detected in agent log [REDACTED]", "remove secret material at source"));
        }
    }
    for file in input.changed_files {
        let path = file.path.to_string_lossy().replace('\\', "/");
        if !contained(&root, &file.path) {
            report.findings.push(make_finding("HYG-001", &path, 1,
                "path escapes repository root or traverses an external symlink", "use a regular in-repository file"));
            continue;
        }
        for (index, line) in file.content.lines().enumerate() {
            let number = index as u64 + 1;
            if contains_secret(line) {
                report.findings.push(make_finding("SEC-001", &path, number,
                    "hardcoded credential detected [REDACTED]", "read the credential from a secret reference"));
            }
            if insecure(line) {
                report.findings.push(make_finding("SEC-002", &path, number,
                    "unsafe construct or high-risk API detected", "replace with a memory-safe, reviewed API"));
            }
            if stub(line) {
                report.findings.push(make_finding("SEC-003", &path, number,
                    "unfinished implementation or executable stub detected", "implement the behavior or remove the stub"));
            }
        }
    }
    for call in input.tool_invocations {
        let denied = input.commands.deny.iter().any(|rule| rule.scope == call.scope
            && rule.command == call.command && call.args.starts_with(&rule.args_prefix))
            || call.args.iter().any(|v| v.contains("..") || v.starts_with('/') || v.contains("://"));
        let allowed = input.commands.allow.iter().any(|rule| rule.scope == call.scope
            && rule.command == call.command && call.args.starts_with(&rule.args_prefix));
        if denied || !allowed {
            report.findings.push(make_finding("SEC-004", "<agent-tool>", 1,
                "tool invocation is outside the scoped command policy", "allow the exact command and argument prefix for this scope"));
        }
    }
    // Redact before the caller can log, persist, or display agent output.
    report.redacted_logs = input.agent_logs.iter().map(|line| redact(line)).collect();
    for name in input.env_var_names {
        let name = name.to_ascii_uppercase();
        if ["SECRET_VALUE", "TOKEN_VALUE", "PASSWORD_VALUE"].iter().any(|v| name.contains(v)) {
            report.findings.push(make_finding("SEC-001", "<environment>", 1,
                "environment input name suggests raw secret material", "pass a secret reference, not a secret value"));
        }
    }
    Ok(report)
}

fn make_finding(rule_id: &'static str, file: &str, line: u64, message: &str, fix: &str) -> Finding {
    Finding { rule_id, file: file.into(), line_start: line, line_end: line,
        message: message.into(), fix_hint: fix.into() }
}
fn contained(root: &Path, relative: &Path) -> bool {
    if relative.is_absolute() || relative.components().any(|c|
        matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_))) { return false; }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else { continue };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let Ok(target) = fs::canonicalize(&current) else { return false };
                if !target.starts_with(root) { return false; }
                current = target;
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !current.starts_with(root) { return false; }
            }
            Err(_) => return false,
        }
    }
    current.starts_with(root)
}
fn contains_secret(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if line.contains("-----BEGIN") && line.contains("PRIVATE KEY-----") { return true; }
    if ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-", "akia"].iter().any(|p| lower.contains(p)) { return true; }
    for key in ["api_key", "apikey", "access_token", "auth_token", "token", "password", "secret", "client_secret"] {
        if let Some(pos) = lower.find(key) {
            if let Some((_, value)) = line[pos + key.len()..].split_once('=') {
                let value = value.trim().trim_start_matches([' ', '\'', '"'])
                    .trim_end_matches([';', ',', ' ', '\'', '"']);
                if value.len() >= 8 && !value.starts_with('$') && !value.starts_with("env::") { return true; }
            }
        }
    }
    false
}
fn redact(line: &str) -> String {
    if line.contains("-----BEGIN") && line.contains("PRIVATE KEY-----") { return "[REDACTED PRIVATE KEY]".into(); }
    let mut out = line.to_owned();
    for prefix in ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-", "AKIA"] {
        let mut pos = 0;
        while pos < out.len() {
            let Some(offset) = out[pos..].find(prefix) else { break };
            let start = pos + offset;
            let end = out[start..].find(|c: char| c.is_whitespace() || ['"', '\'', ',', ';'].contains(&c))
                .map(|n| start + n).unwrap_or(out.len());
            if end > start + prefix.len() {
                out.replace_range(start..end, "[REDACTED]");
                pos = start + 10;
            } else { pos = start + prefix.len(); }
        }
    }
    let lower = out.to_ascii_lowercase();
    for key in ["api_key", "apikey", "access_token", "auth_token", "token", "password", "secret", "client_secret"] {
        if let Some(pos) = lower.find(key) {
            if let Some(eq) = out[pos + key.len()..].find('=') {
                let start = pos + key.len() + eq + 1;
                let value_start = out[start..].find(|c: char| !c.is_whitespace()).map(|n| start + n).unwrap_or(out.len());
                let end = out[value_start..].find(|c: char| c.is_whitespace() || [',', ';'].contains(&c))
                    .map(|n| value_start + n).unwrap_or(out.len());
                if end > value_start { out.replace_range(value_start..end, "[REDACTED]"); }
            }
        }
    }
    out
}
fn insecure(line: &str) -> bool {
    let s = line.trim();
    s.contains("unsafe {") || s.starts_with("unsafe fn ") || s.starts_with("unsafe impl ")
        || ["std::mem::transmute", "from_raw_parts", "from_utf8_unchecked", "set_var("].iter().any(|v| s.contains(v))
}
fn stub(line: &str) -> bool {
    ["todo!(", "unimplemented!(", "TODO:", "FIXME:", "IMPLEMENT ME"].iter().any(|v| line.trim().contains(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    fn root() -> PathBuf {
        let n = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!("policy-guard-{n}"));
        fs::create_dir_all(&p).unwrap_or_else(|e| panic!("temp dir: {e}")); p
    }
    fn run<'a>(r: &'a Path, files: &'a [ChangedFile], logs: &'a [String], envs: &'a [String],
        calls: &'a [ToolInvocation], policy: &'a CommandPolicy) -> Result<GuardReport, PolicyError> {
        evaluate_policy_guard(&GuardInput { repository_root:r, changed_files:files, agent_logs:logs,
            env_var_names:envs, tool_invocations:calls, commands:policy })
    }
    #[test]
    fn table_driven_rule_ids_and_log_redaction() {
        let r = root();
        for (rule, source) in [
            ("SEC-001", "const API_KEY: &str = \"sk-livecredential123\";"),
            ("SEC-002", "unsafe { core::ptr::read(ptr) };"),
            ("SEC-003", "todo!(\"finish auth\");"),
        ] {
            let files = [ChangedFile { path:"src/check.rs".into(), content:source.into() }];
            assert!(run(&r, &files, &[], &[], &[], &CommandPolicy::default())
                .is_ok_and(|v| v.findings.iter().any(|f| f.rule_id == rule)));
        }
        let envs = ["SECRET_VALUE".into()];
        assert!(run(&r, &[], &[], &envs, &[], &CommandPolicy::default())
            .is_ok_and(|v| v.findings.iter().any(|f| f.rule_id == "SEC-001")));
        let logs = ["token=ghp_sensitivecredential123".into()];
        let result = run(&r, &[], &logs, &[], &[], &CommandPolicy::default());
        assert!(result.is_ok_and(|v| v.findings.iter().any(|f| f.rule_id == "SEC-001")
            && v.redacted_logs[0].contains("[REDACTED]")
            && !v.redacted_logs[0].contains("ghp_sensitivecredential123")));
        let calls = [ToolInvocation { scope:"build".into(), command:"sh".into(), args:vec!["-c".into()] }];
        assert!(run(&r, &[], &[], &[], &calls, &CommandPolicy::default())
            .is_ok_and(|v| v.findings.iter().any(|f| f.rule_id == "SEC-004")));
        let outside = [ChangedFile { path:"../outside".into(), content:"safe".into() }];
        assert!(run(&r, &outside, &[], &[], &[], &CommandPolicy::default())
            .is_ok_and(|v| v.findings.iter().any(|f| f.rule_id == "HYG-001")));
        let _ = fs::remove_dir_all(r);
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_targets_outside_repository() {
        use std::os::unix::fs::symlink;
        let r = root();
        let outside = r.with_extension("external");
        let _ = fs::create_dir_all(&outside);
        let link = r.join("external-link");
        if symlink(&outside, &link).is_ok() {
            let files = [ChangedFile { path:"external-link/secret.rs".into(), content:"safe".into() }];
            let result = run(&r, &files, &[], &[], &[], &CommandPolicy::default());
            assert!(result.is_ok_and(|v| v.findings.iter().any(|f| f.rule_id == "HYG-001")));
        }
        let _ = fs::remove_dir_all(r);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn scoped_allow_and_deny_rules() {
        let r = root();
        let policy = CommandPolicy { allow:vec![ScopedCommand { scope:"tests".into(), command:"cargo".into(), args_prefix:vec!["test".into()] }], deny:vec![ScopedCommand { scope:"tests".into(), command:"rm".into(), args_prefix:vec![] }] };
        let ok = [ToolInvocation { scope:"tests".into(), command:"cargo".into(), args:vec!["test".into()] }];
        assert!(run(&r, &[], &[], &[], &ok, &policy).is_ok_and(|v| v.findings.is_empty()));
        let bad = [ToolInvocation { scope:"tests".into(), command:"rm".into(), args:vec!["-rf".into()] }];
        assert!(run(&r, &[], &[], &[], &bad, &policy).is_ok_and(|v| v.findings.iter().any(|f| f.rule_id == "SEC-004")));
        let _ = fs::remove_dir_all(r);
    }
}

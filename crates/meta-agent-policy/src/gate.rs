use crate::{Finding, PolicyError};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub struct DiffInput<'a> {
    pub patch: &'a str,
    pub max_added_lines: usize,
    pub max_files: usize,
}

pub fn evaluate_diff(input: &DiffInput<'_>) -> Result<Vec<Finding>, PolicyError> {
    let started = Instant::now();
    let mut findings = Vec::new();
    let mut added = 0usize;
    let mut files = 0usize;
    let mut current_file = String::new();
    let mut line = 0u64;
    let mut blocks: HashMap<Vec<String>, (String, u64)> = HashMap::new();

    for raw in input.patch.lines() {
        if started.elapsed() > Duration::from_millis(250) {
            return Err(PolicyError::Timeout);
        }
        if let Some(path) = raw.strip_prefix("+++ b/") {
            current_file = path.to_owned();
            files = files.saturating_add(1);
            continue;
        }
        if raw.starts_with("@@ ") {
            line = parse_new_line(raw).unwrap_or(1);
            continue;
        }
        let Some(added_line) = raw.strip_prefix('+') else {
            if !raw.starts_with('-') && !raw.starts_with('\\') {
                line = line.saturating_add(1);
            }
            continue;
        };
        added = added.saturating_add(1);
        if let Some(api) = deprecated_api(added_line) {
            findings.push(Finding {
                rule_id: "DIFF-003",
                file: current_file.clone(),
                line_start: line.max(1),
                line_end: line.max(1),
                message: format!("outdated Rust API introduced: {api}"),
                fix_hint: "replace with the current stable standard-library API".into(),
            });
        }
        let tokens = tokenize(added_line);
        for window in tokens.windows(8) {
            let key = window.to_vec();
            if let Some((first_file, first_line)) = blocks.get(&key) {
                if first_file != &current_file || *first_line != line {
                    findings.push(Finding {
                        rule_id: "DIFF-002",
                        file: current_file.clone(),
                        line_start: line.max(1),
                        line_end: line.max(1),
                        message: format!("duplicate token block also appears at {first_file}:{first_line}"),
                        fix_hint: "extract shared logic or remove the duplicate block".into(),
                    });
                    break;
                }
            } else {
                blocks.insert(key, (current_file.clone(), line));
            }
        }
        line = line.saturating_add(1);
    }

    if added > input.max_added_lines || files > input.max_files {
        findings.push(Finding {
            rule_id: "DIFF-001",
            file: "Cargo.toml".into(),
            line_start: 1,
            line_end: 1,
            message: format!(
                "change budget exceeded: {added} added lines across {files} files (limits {} lines, {} files)",
                input.max_added_lines, input.max_files
            ),
            fix_hint: "split the change or remove unnecessary code".into(),
        });
    }
    if started.elapsed() > Duration::from_millis(250) {
        return Err(PolicyError::Timeout);
    }
    Ok(findings)
}

fn parse_new_line(header: &str) -> Option<u64> {
    let plus = header.split('+').nth(1)?;
    let number = plus.split([',', ' ']).next()?;
    number.parse().ok()
}

fn tokenize(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    for ch in line.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            token.push(ch);
        } else if !token.is_empty() {
            tokens.push(std::mem::take(&mut token));
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    tokens
}

fn deprecated_api(line: &str) -> Option<&'static str> {
    [
        ("std::mem::uninitialized", "std::mem::uninitialized"),
        ("std::env::home_dir", "std::env::home_dir"),
        ("std::sync::atomic::spin_loop_hint", "spin_loop_hint"),
        ("std::panic::PanicInfo", "std::panic::PanicInfo"),
    ]
    .iter()
    .find_map(|(needle, name)| line.contains(needle).then_some(*name))
}

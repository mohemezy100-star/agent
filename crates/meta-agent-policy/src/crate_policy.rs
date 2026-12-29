use crate::{Finding, PolicyError};
use std::fs;
use std::path::Path;

pub fn evaluate_crate_policy(
    manifest_path: &Path,
    lock_path: &Path,
) -> Result<Vec<Finding>, PolicyError> {
    let manifest = fs::read_to_string(manifest_path)?;
    let lock = match fs::read_to_string(lock_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(vec![Finding {
                rule_id: "CRATE-001",
                file: lock_path.display().to_string(),
                line_start: 1,
                line_end: 1,
                message: "Cargo.lock is missing; dependency resolution is not reproducible".into(),
                fix_hint: "generate and commit Cargo.lock with the workspace toolchain".into(),
            }]);
        }
        Err(error) => return Err(PolicyError::Io(error)),
    };

    let dependencies = manifest_dependencies(&manifest);
    let locked = lock_packages(&lock);
    let sources = rust_sources(manifest_path.parent().unwrap_or_else(|| Path::new(".")))?;
    let mut findings = Vec::new();
    for (name, requirement) in dependencies {
        let identifier = name.replace('-', "_");
        let used = sources.iter().any(|source| {
            source.contains(&format!("{identifier}::"))
                || source.contains(&format!("use {identifier}"))
                || source.contains(&format!("#[{identifier}"))
        });
        if !used {
            findings.push(Finding {
                rule_id: "CRATE-001",
                file: manifest_path.display().to_string(),
                line_start: 1,
                line_end: 1,
                message: format!("dependency {name} is declared but not referenced by Rust sources"),
                fix_hint: "remove the unused dependency from workspace dependencies".into(),
            });
            continue;
        }
        let matched = locked.iter().any(|(locked_name, version)| {
            locked_name == &name && requirement_matches(&requirement, version)
        });
        if !matched {
            findings.push(Finding {
                rule_id: "CRATE-001",
                file: manifest_path.display().to_string(),
                line_start: 1,
                line_end: 1,
                message: format!("dependency {name} ({requirement}) is absent or older than its manifest requirement in Cargo.lock"),
                fix_hint: "remove unused dependencies or refresh Cargo.lock using cargo update".into(),
            });
        }
    }
    Ok(findings)
}

fn manifest_dependencies(source: &str) -> Vec<(String, String)> {
    let mut in_dependencies = false;
    let mut found = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_dependencies = trimmed == "[dependencies]" || trimmed == "[workspace.dependencies]";
            continue;
        }
        if !in_dependencies || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((name, value)) = trimmed.split_once('=') else { continue };
        let value = value.trim();
        let version = if let Some(start) = value.find("version") {
            value[start..].split_once('"').and_then(|(_, rest)| rest.split_once('"').map(|(v, _)| v))
        } else {
            value.trim_matches('"').split_whitespace().next()
        };
        if let Some(version) = version {
            found.push((name.trim().to_owned(), version.to_owned()));
        }
    }
    found
}

fn lock_packages(source: &str) -> Vec<(String, String)> {
    let mut packages = Vec::new();
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    for line in source.lines().chain(std::iter::once("")) {
        let trimmed = line.trim();
        if trimmed == "[[package]]" || trimmed.is_empty() {
            if let (Some(package), Some(release)) = (name.take(), version.take()) {
                packages.push((package, release));
            }
            continue;
        }
        if let Some(value) = trimmed.strip_prefix("name = ") {
            name = Some(value.trim_matches('"').to_owned());
        } else if let Some(value) = trimmed.strip_prefix("version = ") {
            version = Some(value.trim_matches('"').to_owned());
        }
    }
    packages
}

fn requirement_matches(requirement: &str, locked: &str) -> bool {
    let requirement = requirement.trim();
    if requirement == "*" || requirement.is_empty() {
        return true;
    }
    let inclusive_minimum = requirement.starts_with(">=");
    let operator = requirement.chars().next().filter(|ch| matches!(ch, '^' | '~' | '=' | '>'));
    let minimum = if inclusive_minimum {
        &requirement[2..]
    } else {
        requirement.trim_start_matches(['^', '~', '=', '>', '<', ' '])
    };
    let Some(required) = version_tuple(minimum) else { return true };
    let Some(actual) = version_tuple(locked) else { return false };
    match operator {
        Some('=') => actual == required,
        Some('>') if !inclusive_minimum => actual > required,
        Some('>') => actual >= required,
        Some('~') => actual >= required && actual.0 == required.0 && actual.1 == required.1,
        _ => {
            let compatible = match required {
                (0, 0, _) => actual.0 == 0 && actual.1 == 0 && actual.2 == required.2,
                (0, minor, _) => actual.0 == 0 && actual.1 == minor,
                (major, _, _) => actual.0 == major,
            };
            actual >= required && compatible
        }
    }
}

fn version_tuple(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split(['.', '-', '+']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

fn rust_sources(root: &Path) -> Result<Vec<String>, PolicyError> {
    let mut pending = vec![root.join("crates")];
    let mut sources = Vec::new();
    while let Some(directory) = pending.pop() {
        if !directory.exists() {
            continue;
        }
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().and_then(|value| value.to_str()).unwrap_or("");
                if name != "target" && name != ".git" {
                    pending.push(path);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                sources.push(fs::read_to_string(path)?);
            }
        }
    }
    Ok(sources)
}

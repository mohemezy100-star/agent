use meta_agent_policy::{evaluate_crate_policy, evaluate_diff, exit_code, DiffInput};
use std::env;
use std::path::Path;
use std::process::{Command, ExitCode};

struct Args {
    base: String,
    head: String,
    manifest: String,
    lock: String,
    max_added_lines: usize,
    max_files: usize,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        base: "origin/main".into(),
        head: "HEAD".into(),
        manifest: "Cargo.toml".into(),
        lock: "Cargo.lock".into(),
        max_added_lines: 500,
        max_files: 30,
    };
    let mut values = env::args().skip(1);
    while let Some(flag) = values.next() {
        let value = values.next().ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--base" => args.base = value,
            "--head" => args.head = value,
            "--manifest" => args.manifest = value,
            "--lock" => args.lock = value,
            "--max-added-lines" => args.max_added_lines = value.parse().map_err(|_| "invalid line limit")?,
            "--max-files" => args.max_files = value.parse().map_err(|_| "invalid file limit")?,
            _ => return Err(format!("unknown flag: {flag}")),
        }
    }
    Ok(args)
}

fn run() -> Result<i32, String> {
    let args = parse_args()?;
    let range = format!("{}..{}", args.base, args.head);
    let output = Command::new("git")
        .args(["diff", "--no-ext-diff", "--unified=0", &range])
        .output()
        .map_err(|error| format!("cannot execute git diff: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let patch = String::from_utf8(output.stdout).map_err(|error| error.to_string())?;
    let input = DiffInput {
        patch: &patch,
        max_added_lines: args.max_added_lines,
        max_files: args.max_files,
    };
    let mut findings = evaluate_diff(&input).map_err(|error| error.to_string())?;
    findings.extend(
        evaluate_crate_policy(Path::new(&args.manifest), Path::new(&args.lock))
            .map_err(|error| error.to_string())?,
    );
    for finding in &findings {
        println!("{}", finding.to_ndjson());
    }
    Ok(exit_code(&findings, false))
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code as u8),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

use meta_agent_policy::{benchmark_report, ReportInput};

fn main() {
    let repeated = "Compiling sample v0.1.0\nerror[E0308]: src/lib.rs:14:5 mismatched types\n";
    let stdout = repeated.repeat(1_048_576 / repeated.len() + 1);
    let input = ReportInput {
        stdout: &stdout,
        stderr: "",
        cargo_diagnostics: "",
        diff_stats: "",
        findings_ndjson: "",
        unchanged_context: &[],
    };
    let (input_bytes, output_bytes, elapsed_ms) = benchmark_report(&input);
    let reduction = if input_bytes == 0 { 0 } else {
        100usize.saturating_sub(output_bytes.saturating_mul(100) / input_bytes)
    };
    println!("| 1 MB context | {reduction}% | {elapsed_ms} ms |");
    assert!(reduction >= 40, "retention reduction target missed");
    assert!(elapsed_ms <= 50, "latency target missed");
}

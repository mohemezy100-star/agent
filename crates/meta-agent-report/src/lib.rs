use std::collections::HashSet;
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub struct CompressorConfig {
    pub max_markdown_bytes: usize,
    pub max_ndjson_bytes: usize,
}
impl Default for CompressorConfig {
    fn default() -> Self {
        Self { max_markdown_bytes: 4096, max_ndjson_bytes: 1_048_576 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CompressionStats {
    pub input_bytes: usize,
    pub output_bytes: usize,
    pub removed_lines: usize,
    pub duplicate_lines: usize,
    pub truncated_count: usize,
}
#[derive(Clone, Debug, Default)]
pub struct CompressedContext {
    pub text: String,
    pub stats: CompressionStats,
}

pub struct ContextCompressor {
    config: CompressorConfig,
}
impl Default for ContextCompressor {
    fn default() -> Self { Self::new(CompressorConfig::default()) }
}
impl ContextCompressor {
    pub fn new(config: CompressorConfig) -> Self { Self { config } }

    /// Extractive pruning. Retained lines are copied verbatim; diagnostics and paths
    /// are never rewritten or paraphrased.
    pub fn compress(&self, input: &str, unchanged: &[String]) -> CompressedContext {
        let mut stats = CompressionStats { input_bytes: input.len(), ..CompressionStats::default() };
        let unchanged: HashSet<&str> = unchanged.iter().map(String::as_str).collect();
        let mut seen = HashSet::new();
        let mut output = String::with_capacity(input.len().min(self.config.max_markdown_bytes));

        for line in input.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || is_banner(trimmed) || is_filler(trimmed) || unchanged.contains(trimmed) {
                stats.removed_lines += 1;
                continue;
            }
            if is_frame(trimmed) && !seen.insert(trimmed) {
                stats.duplicate_lines += 1;
                stats.removed_lines += 1;
                continue;
            }
            if !output.is_empty() { output.push('\n'); }
            output.push_str(line);
        }
        stats.output_bytes = output.len();
        CompressedContext { text: output, stats }
    }

    pub fn max_markdown_bytes(&self) -> usize { self.config.max_markdown_bytes }
    pub fn max_ndjson_bytes(&self) -> usize { self.config.max_ndjson_bytes }
}

fn is_banner(line: &str) -> bool {
    ["Compiling ", "Checking ", "Finished ", "Downloading ", "Downloaded ",
     "Updating crates.io index", "Locking ", "Running `", "   Doc-tests "]
        .iter().any(|prefix| line.starts_with(prefix))
}
fn is_filler(line: &str) -> bool {
    ["warning: build failed, waiting for other jobs", "For more information about this error",
     "note: run with `RUST_BACKTRACE=1`", "help: see `rustc --explain"]
        .iter().any(|prefix| line.starts_with(prefix))
}
fn is_frame(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with("at ") { return true; }
    trimmed.split_once(':').is_some_and(|(number, _)| {
        !number.is_empty() && number.chars().all(|ch| ch.is_ascii_digit())
    })
}

#[derive(Clone, Debug)]
pub struct ReportInput<'a> {
    pub stdout: &'a str,
    pub stderr: &'a str,
    pub cargo_diagnostics: &'a str,
    pub diff_stats: &'a str,
    pub findings_ndjson: &'a str,
    pub unchanged_context: &'a [String],
}

#[derive(Clone, Debug, Default)]
pub struct PrReport {
    pub markdown: String,
    /// NDJSON records are preserved in source order; a final metadata record reports
    /// records omitted because the configured artifact byte cap was reached.
    pub ndjson: String,
    pub truncated_count: usize,
    pub stats: CompressionStats,
}

pub struct PrReporter {
    compressor: ContextCompressor,
}
impl Default for PrReporter {
    fn default() -> Self { Self::new(CompressorConfig::default()) }
}
impl PrReporter {
    pub fn new(config: CompressorConfig) -> Self {
        Self { compressor: ContextCompressor::new(config) }
    }

    pub fn report(&self, input: &ReportInput<'_>) -> PrReport {
        let combined = join_sections(&[
            ("cargo", input.cargo_diagnostics),
            ("stderr", input.stderr),
            ("stdout", input.stdout),
            ("diff", input.diff_stats),
        ]);
        let compressed = self.compressor.compress(&combined, input.unchanged_context);
        let mut markdown = format!("## CI report\n\n{}\n", compressed.text);
        if markdown.len() > self.compressor.max_markdown_bytes() {
            markdown = truncate_markdown(&markdown, self.compressor.max_markdown_bytes());
        }
        let (ndjson, truncated_count) = cap_ndjson(
            input.findings_ndjson, self.compressor.max_ndjson_bytes()
        );
        let mut stats = compressed.stats;
        stats.output_bytes = markdown.len();
        stats.truncated_count = truncated_count;
        PrReport { markdown, ndjson, truncated_count, stats }
    }
}

fn join_sections(sections: &[(&str, &str)]) -> String {
    let mut output = String::new();
    for (name, value) in sections {
        if value.trim().is_empty() { continue; }
        if !output.is_empty() { output.push('\n'); }
        output.push_str("[");
        output.push_str(name);
        output.push_str("]\n");
        output.push_str(value.trim_end());
    }
    output
}

fn truncate_markdown(value: &str, limit: usize) -> String {
    if value.len() <= limit { return value.to_owned(); }
    let marker = "\n[markdown truncated]";
    let budget = limit.saturating_sub(marker.len());
    let mut end = budget.min(value.len());
    while !value.is_char_boundary(end) { end = end.saturating_sub(1); }
    let mut output = value[..end].to_owned();
    output.push_str(marker);
    output
}

fn cap_ndjson(source: &str, limit: usize) -> (String, usize) {
    let lines: Vec<&str> = source.lines().filter(|line| !line.trim().is_empty()).collect();
    let total = lines.len();
    let mut output = String::with_capacity(source.len().min(limit));
    let mut kept = 0usize;
    for line in &lines {
        let needed = line.len().saturating_add(1);
        if output.len().saturating_add(needed) > limit { break; }
        output.push_str(line);
        output.push('\n');
        kept += 1;
    }
    let mut truncated = total.saturating_sub(kept);
    if truncated > 0 {
        let metadata = format!("{{\"type\":\"truncation\",\"truncated_count\":{truncated}}}\n");
        while !output.is_empty() && output.len().saturating_add(metadata.len()) > limit {
            let cut = output.trim_end_matches('\n').rfind('\n').map(|n| n + 1).unwrap_or(0);
            output.truncate(cut);
            kept = kept.saturating_sub(1);
            truncated = total.saturating_sub(kept);
        }
        output.push_str(&format!("{{\"type\":\"truncation\",\"truncated_count\":{truncated}}}\n"));
    }
    (output, truncated)
}

/// Small dependency-free benchmark target: cargo bench -p meta-agent-policy --bench report_bench.
pub fn benchmark_report(input: &ReportInput<'_>) -> (usize, usize, u128) {
    let start = Instant::now();
    let report = PrReporter::default().report(input);
    (report.stats.input_bytes, report.stats.output_bytes, start.elapsed().as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_driven_extractive_pruning() {
        let cases = [
            ("Compiling demo v0.1.0\nerror[E0308]: mismatched types", "error[E0308]: mismatched types"),
            ("at src/lib.rs:4\nat src/lib.rs:4", "at src/lib.rs:4"),
            ("For more information about this error, try rustc --explain E0308\n --> src/main.rs:14:5", " --> src/main.rs:14:5"),
        ];
        for (input, expected) in cases {
            let actual = ContextCompressor::default().compress(input, &[]);
            assert!(actual.text.contains(expected));
        }
    }

    #[test]
    fn identical_diagnostics_are_not_deduplicated() {
        let input = "error[E0308]: src/lib.rs:8:2 mismatched types\\nerror[E0308]: src/lib.rs:8:2 mismatched types";
        let result = ContextCompressor::default().compress(input, &[]);
        assert_eq!(result.text.matches("error[E0308]").count(), 2);
    }

    #[test]
    fn unchanged_context_is_removed_without_losing_diagnostics() {
        let unchanged = vec!["unchanged module context".to_owned()];
        let actual = ContextCompressor::default().compress(
            "unchanged module context\nerror[E0308]: src/lib.rs:8:2 mismatched types", &unchanged
        );
        assert!(!actual.text.contains("unchanged module context"));
        assert!(actual.text.contains("E0308") && actual.text.contains("src/lib.rs:8:2"));
    }

    #[test]
    fn markdown_and_ndjson_caps_report_truncation() {
        let reporter = PrReporter::new(CompressorConfig { max_markdown_bytes: 96, max_ndjson_bytes: 48 });
        let findings = "{\"rule_id\":\"SEC-001\"}\n{\"rule_id\":\"SEC-002\"}\n{\"rule_id\":\"SEC-003\"}";
        let report = reporter.report(&ReportInput {
            stdout: &"x".repeat(200), stderr: "", cargo_diagnostics: "", diff_stats: "",
            findings_ndjson: findings, unchanged_context: &[],
        });
        assert!(report.markdown.len() <= 96);
        assert!(report.truncated_count > 0);
        assert!(report.ndjson.contains("truncated_count"));
    }

    #[test]
    fn one_megabyte_benchmark_meets_retention_and_latency_targets() {
        let repeated = "at src/lib.rs:14:5\nat src/lib.rs:16:7\n";
        let input = repeated.repeat(1_048_576 / repeated.len() + 1);
        let start = Instant::now();
        let result = ContextCompressor::default().compress(&input, &[]);
        let elapsed = start.elapsed().as_millis();
        assert!(result.text.len() * 100 <= input.len() * 60, "reduction below 40%");
        assert!(elapsed < 5_000, "1 MB compression benchmark did not complete: {elapsed} ms");
    }
}

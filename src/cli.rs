//! Command-line parsing, input discovery, reporting, and exit-code handling.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::complexity;
use crate::crap::{self, CrapScore};
use crate::lcov;

const USAGE: &str = "\
crap4rs — CRAP scores (complexity² × (1−coverage)³ + complexity) for Rust.

Usage: crap4rs --lcov <tracefile> [options] [source-dir ...]

Options:
  --lcov <file>       lcov tracefile (e.g. from cargo llvm-cov --lcov). Required;
                      repeat to merge several tracefiles (max hits per line).
  --threshold <n>     failure bar, a finite number > 0; any function above it
                      fails the run (default 6)
  --all               list every function, not just those above the threshold
  --json              machine-readable output
Source dirs default to the current directory; target/, vendor/, node_modules/,
tmp/, and .git/ are skipped. Unreadable or unparseable Rust files fail the run.

Exit codes: 0 ok; 1 usage/input error, or no functions found to analyze;
2 functions above the threshold.";

const SKIPPED_DIRECTORIES: [&str; 5] = ["target", "vendor", "node_modules", "tmp", ".git"];

struct Options {
    lcov_paths: Vec<String>,
    source_dirs: Vec<String>,
    threshold: f64,
    show_all: bool,
    json: bool,
}

pub fn run<W: Write, E: Write>(args: &[String], stdout: &mut W, stderr: &mut E) -> i32 {
    Runner { stdout, stderr }.run(args)
}

/// One command invocation. Keeping streams on the instance makes the entry
/// point straightforward to exercise without redirecting process globals.
struct Runner<'a, W: Write, E: Write> {
    stdout: &'a mut W,
    stderr: &'a mut E,
}

impl<W: Write, E: Write> Runner<'_, W, E> {
    fn run(&mut self, args: &[String]) -> i32 {
        let options = match self.parse_arguments(args) {
            Ok(options) => options,
            Err(exit_code) => return exit_code,
        };
        if !self.inputs_usable(&options) {
            return 1;
        }
        let scores = match self.analyze(&options) {
            Ok(scores) => scores,
            Err(exit_code) => return exit_code,
        };
        self.gate(&options, scores)
    }

    fn parse_arguments(&mut self, args: &[String]) -> Result<Options, i32> {
        let mut options = Options {
            lcov_paths: Vec::new(),
            source_dirs: Vec::new(),
            threshold: 6.0,
            show_all: false,
            json: false,
        };
        let mut index = 0;
        while index < args.len() {
            index += self.apply_argument(args, index, &mut options)?;
        }
        if options.source_dirs.is_empty() {
            options.source_dirs.push(".".to_string());
        }
        Ok(options)
    }

    fn apply_argument(
        &mut self,
        args: &[String],
        index: usize,
        options: &mut Options,
    ) -> Result<usize, i32> {
        match args[index].as_str() {
            "--help" | "-h" => {
                let _ = writeln!(self.stdout, "{USAGE}");
                Err(0)
            }
            "--all" => {
                options.show_all = true;
                Ok(1)
            }
            "--json" => {
                options.json = true;
                Ok(1)
            }
            _ => self.apply_value_or_source(args, index, options),
        }
    }

    fn apply_value_or_source(
        &mut self,
        args: &[String],
        index: usize,
        options: &mut Options,
    ) -> Result<usize, i32> {
        match args[index].as_str() {
            "--lcov" => self.apply_lcov(args, index, options),
            "--threshold" => self.apply_threshold(args, index, options),
            argument if argument.starts_with('-') => {
                let _ = writeln!(self.stderr, "Unknown option: {argument}\n\n{USAGE}");
                Err(1)
            }
            source_dir => {
                options.source_dirs.push(source_dir.to_string());
                Ok(1)
            }
        }
    }

    fn apply_lcov(
        &mut self,
        args: &[String],
        index: usize,
        options: &mut Options,
    ) -> Result<usize, i32> {
        match args.get(index + 1) {
            Some(path) => {
                options.lcov_paths.push(path.clone());
                Ok(2)
            }
            None => Err(self.missing_value("--lcov")),
        }
    }

    fn apply_threshold(
        &mut self,
        args: &[String],
        index: usize,
        options: &mut Options,
    ) -> Result<usize, i32> {
        match args.get(index + 1) {
            Some(value) => {
                options.threshold =
                    usable_threshold(value).ok_or_else(|| self.invalid_threshold(value))?;
                Ok(2)
            }
            None => Err(self.missing_value("--threshold")),
        }
    }

    fn missing_value(&mut self, flag: &str) -> i32 {
        let _ = writeln!(self.stderr, "Missing value for {flag}.\n\n{USAGE}");
        1
    }

    fn invalid_threshold(&mut self, value: &str) -> i32 {
        let _ = writeln!(
            self.stderr,
            "Invalid --threshold '{value}': must be a finite number greater than zero."
        );
        1
    }

    fn inputs_usable(&mut self, options: &Options) -> bool {
        if options.lcov_paths.is_empty() {
            let _ = writeln!(
                self.stderr,
                "Missing required --lcov <tracefile>.\n\n{USAGE}"
            );
            return false;
        }
        self.tracefiles_exist(&options.lcov_paths) && self.source_dirs_exist(&options.source_dirs)
    }

    fn tracefiles_exist(&mut self, paths: &[String]) -> bool {
        let mut usable = true;
        for path in paths {
            if !Path::new(path).is_file() {
                let _ = writeln!(self.stderr, "lcov tracefile not found: {path}");
                usable = false;
            }
        }
        usable
    }

    fn source_dirs_exist(&mut self, directories: &[String]) -> bool {
        let mut usable = true;
        for directory in directories {
            let path = Path::new(directory);
            if path.is_dir() {
                continue;
            }
            let message = if path.is_file() {
                format!("source path is a file, not a directory: {directory}")
            } else {
                format!("source directory not found: {directory}")
            };
            let _ = writeln!(self.stderr, "{message}");
            usable = false;
        }
        usable
    }

    fn analyze(&mut self, options: &Options) -> Result<Vec<CrapScore>, i32> {
        let texts = self.read_tracefiles(&options.lcov_paths)?;
        let hits = lcov::parse_many(texts.iter().map(String::as_str));

        let mut scores = Vec::new();
        for file in source_files(&options.source_dirs) {
            scores.extend(self.score_file(&file, &hits)?);
        }
        Ok(scores)
    }

    fn read_tracefiles(&mut self, paths: &[String]) -> Result<Vec<String>, i32> {
        let mut texts = Vec::new();
        for path in paths {
            texts.push(fs::read_to_string(path).map_err(|error| {
                let _ = writeln!(self.stderr, "crap4rs: cannot read input: {path}: {error}");
                1
            })?);
        }
        Ok(texts)
    }

    fn score_file(&mut self, file: &str, hits: &lcov::FileHits) -> Result<Vec<CrapScore>, i32> {
        let source = fs::read_to_string(file).map_err(|error| {
            let _ = writeln!(self.stderr, "crap4rs: cannot read source: {file}: {error}");
            1
        })?;
        let methods = complexity::analyze(file, &source).map_err(|error| {
            let _ = writeln!(
                self.stderr,
                "crap4rs: cannot analyze {file}: not parseable as Rust ({error})"
            );
            1
        })?;
        let file_hits = lcov::for_file(hits, file);
        Ok(methods
            .into_iter()
            .map(|m| crap::score(m, file_hits))
            .collect())
    }

    fn gate(&mut self, options: &Options, scores: Vec<CrapScore>) -> i32 {
        let mut failures: Vec<&CrapScore> = scores
            .iter()
            .filter(|score| score.crap > options.threshold)
            .collect();
        sort_by_crap(&mut failures);
        let listed = if options.show_all {
            let mut all: Vec<&CrapScore> = scores.iter().collect();
            sort_by_crap(&mut all);
            all
        } else {
            failures.clone()
        };

        if options.json {
            self.report_json(options, &scores, &failures, &listed);
        } else {
            self.report_text(options, &scores, &failures, &listed);
        }

        if scores.is_empty() {
            return self.no_methods(options);
        }
        if failures.is_empty() {
            0
        } else {
            2
        }
    }

    fn report_json(
        &mut self,
        options: &Options,
        scores: &[CrapScore],
        failures: &[&CrapScore],
        listed: &[&CrapScore],
    ) {
        let report = serde_json::json!({
            "threshold": options.threshold,
            "methods": scores.len(),
            "failures": failures.len(),
            "results": listed.iter().map(|score| json_result(score)).collect::<Vec<_>>(),
        });
        let _ = writeln!(
            self.stdout,
            "{}",
            serde_json::to_string_pretty(&report).expect("report is plain data")
        );
    }

    fn report_text(
        &mut self,
        options: &Options,
        scores: &[CrapScore],
        failures: &[&CrapScore],
        listed: &[&CrapScore],
    ) {
        for score in listed {
            let _ = writeln!(self.stdout, "{}", result_line(score));
        }
        let _ = writeln!(
            self.stdout,
            "crap4rs: {} functions, threshold {}, {}",
            scores.len(),
            format_threshold(options.threshold),
            summary(scores, failures)
        );
    }

    fn no_methods(&mut self, options: &Options) -> i32 {
        let scanned: Vec<String> = options
            .source_dirs
            .iter()
            .map(|d| lcov::normalize_path(d))
            .collect();
        let _ = writeln!(
            self.stderr,
            "crap4rs: no functions found — nothing was analyzed. Scanned: {}",
            scanned.join(", ")
        );
        1
    }
}

fn usable_threshold(value: &str) -> Option<f64> {
    let threshold: f64 = value.trim().parse().ok()?;
    (threshold.is_finite() && threshold > 0.0).then_some(threshold)
}

fn sort_by_crap(scores: &mut [&CrapScore]) {
    scores.sort_by(|a, b| b.crap.total_cmp(&a.crap));
}

fn json_result(score: &CrapScore) -> serde_json::Value {
    serde_json::json!({
        "file": score.method.file,
        "method": score.method.name,
        "line": score.method.start_line,
        "complexity": score.method.complexity,
        "coverage": round_to(score.coverage, 4),
        "instrumentedLines": score.instrumented_lines,
        "crap": round_to(score.crap, 2),
        "crapExact": score.crap,
    })
}

fn round_to(value: f64, places: u32) -> f64 {
    let factor = 10f64.powi(places as i32);
    (value * factor).round() / factor
}

fn result_line(score: &CrapScore) -> String {
    let coverage = format!("{:.1}%", score.coverage * 100.0);
    let suffix = if score.instrumented_lines == 0 {
        "  [no coverage data]"
    } else {
        ""
    };
    format!(
        "{:8.2}  comp {:3}  cov {:>6}  {}:{}  {}{}",
        score.crap,
        score.method.complexity,
        coverage,
        score.method.file,
        score.method.start_line,
        score.method.name,
        suffix
    )
}

fn format_threshold(threshold: f64) -> String {
    if threshold.fract() == 0.0 {
        format!("{}", threshold as i64)
    } else {
        format!("{threshold}")
    }
}

fn summary(scores: &[CrapScore], failures: &[&CrapScore]) -> String {
    if scores.is_empty() {
        "NO FUNCTIONS ANALYZED.".to_string()
    } else if failures.is_empty() {
        "all within threshold.".to_string()
    } else {
        format!("{} ABOVE THRESHOLD.", failures.len())
    }
}

/// Every .rs file under the given directories, deduplicated by absolute path,
/// in a deterministic order.
fn source_files(directories: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();
    for directory in directories {
        let mut in_dir = Vec::new();
        collect_source_files(Path::new(directory), &mut in_dir);
        for file in in_dir {
            if seen.insert(lcov::normalize_path(&file)) {
                found.push(file);
            }
        }
    }
    found
}

fn collect_source_files(directory: &Path, found: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        scan_path(&path, found);
    }
}

fn scan_path(path: &Path, found: &mut Vec<String>) {
    // Symlinks are not followed, so worktree/vendor cycles cannot recurse.
    let Ok(file_type) = fs::symlink_metadata(path).map(|m| m.file_type()) else {
        return;
    };
    if file_type.is_dir() {
        if !skipped_directory(path) {
            collect_source_files(path, found);
        }
    } else if rust_source_file(path, &file_type) {
        found.push(path.to_string_lossy().into_owned());
    }
}

fn rust_source_file(path: &Path, file_type: &fs::FileType) -> bool {
    file_type.is_file() && path.extension().is_some_and(|ext| ext == "rs")
}

fn skipped_directory(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| SKIPPED_DIRECTORIES.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_source_fails_analysis() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing.rs");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut runner = Runner {
            stdout: &mut stdout,
            stderr: &mut stderr,
        };

        let result = runner.score_file(&missing.to_string_lossy(), &lcov::FileHits::new());

        assert_eq!(result.unwrap_err(), 1);
        assert!(String::from_utf8(stderr)
            .unwrap()
            .contains("cannot read source"));
    }
}

//! End-to-end tests: real files on disk through `cli::run`, asserting the
//! same exit-code and reporting contract as crap4rb.

use std::fs;
use std::path::Path;

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = crap4rs::cli::run(&args, &mut stdout, &mut stderr);
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

fn create_dirs_ok(path: &Path) {
    fs::create_dir_all(path).unwrap();
}

#[test]
fn scores_and_gates_a_project() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    create_dirs_ok(&src);

    // simple() is fully covered; branchy() is complex and uncovered.
    let source = "\
pub fn simple() -> i32 {
    1
}

pub fn branchy(x: i32) -> i32 {
    if x > 0 {
        if x > 10 { 2 } else { 3 }
    } else {
        match x {
            -1 => 4,
            -2 => 5,
            _ => 6,
        }
    }
}
";
    fs::write(src.join("lib.rs"), source).unwrap();

    let lib = src.join("lib.rs");
    let lcov = dir.path().join("lcov.info");
    fs::write(
        &lcov,
        format!(
            "SF:{}\nDA:2,5\nDA:6,0\nDA:7,0\nDA:8,0\nDA:10,0\nDA:11,0\nDA:12,0\nDA:13,0\nend_of_record\n",
            lib.display()
        ),
    )
    .unwrap();

    let (code, stdout, _stderr) = run(&[
        "--lcov",
        lcov.to_str().unwrap(),
        dir.path().to_str().unwrap(),
    ]);
    assert_eq!(code, 2, "branchy() must fail the default threshold of 6");
    assert!(stdout.contains("branchy"), "stdout: {stdout}");
    assert!(!stdout.contains("simple"), "stdout: {stdout}");
    assert!(stdout.contains("1 ABOVE THRESHOLD."), "stdout: {stdout}");

    let (code, stdout, _stderr) = run(&[
        "--lcov",
        lcov.to_str().unwrap(),
        "--threshold",
        "50",
        "--all",
        dir.path().to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    assert!(stdout.contains("simple"), "stdout: {stdout}");
    assert!(stdout.contains("all within threshold."), "stdout: {stdout}");
}

#[test]
fn json_report_carries_the_contracted_fields() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("lib.rs"), "pub fn f() -> i32 { 1 }\n").unwrap();
    let lcov = dir.path().join("lcov.info");
    fs::write(
        &lcov,
        format!(
            "SF:{}\nDA:1,1\nend_of_record\n",
            dir.path().join("lib.rs").display()
        ),
    )
    .unwrap();

    let (code, stdout, _stderr) = run(&[
        "--lcov",
        lcov.to_str().unwrap(),
        "--json",
        "--all",
        dir.path().to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["threshold"], 6.0);
    assert_eq!(report["methods"], 1);
    assert_eq!(report["failures"], 0);
    let result = &report["results"][0];
    assert_eq!(result["method"], "f");
    assert_eq!(result["complexity"], 1);
    assert_eq!(result["coverage"], 1.0);
    assert_eq!(result["crap"], 1.0);
    assert!(result["instrumentedLines"].is_u64());
}

#[test]
fn unparseable_files_warn_and_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("good.rs"), "pub fn f() {}\n").unwrap();
    fs::write(dir.path().join("bad.rs"), "fn broken( {\n").unwrap();
    let lcov = dir.path().join("lcov.info");
    fs::write(&lcov, "SF:/nowhere.rs\nDA:1,1\nend_of_record\n").unwrap();

    let (code, stdout, stderr) = run(&[
        "--lcov",
        lcov.to_str().unwrap(),
        "--all",
        dir.path().to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.contains("bad.rs"), "stderr: {stderr}");
    assert!(stdout.contains("[no coverage data]"), "stdout: {stdout}");
}

#[test]
fn skipped_directories_are_not_scanned() {
    let dir = tempfile::tempdir().unwrap();
    create_dirs_ok(&dir.path().join("target"));
    fs::write(dir.path().join("target").join("gen.rs"), "pub fn t() {}\n").unwrap();
    fs::write(dir.path().join("lib.rs"), "pub fn f() {}\n").unwrap();
    let lcov = dir.path().join("lcov.info");
    fs::write(&lcov, "SF:/nowhere.rs\nDA:1,1\nend_of_record\n").unwrap();

    let (_code, stdout, _stderr) = run(&[
        "--lcov",
        lcov.to_str().unwrap(),
        "--all",
        dir.path().to_str().unwrap(),
    ]);
    assert!(stdout.contains("lib.rs"), "stdout: {stdout}");
    assert!(!stdout.contains("gen.rs"), "stdout: {stdout}");
}

#[test]
fn usage_and_input_errors_exit_one() {
    let (code, stdout, _) = run(&["--help"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("Usage: crap4rs"));

    let (code, _, stderr) = run(&[]);
    assert_eq!(code, 1);
    assert!(stderr.contains("Missing required --lcov"));

    let (code, _, stderr) = run(&["--lcov"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("Missing value for --lcov"));

    let (code, _, stderr) = run(&["--lcov", "/no/such/file.info"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("tracefile not found"));

    let (code, _, stderr) = run(&["--lcov", "x", "--threshold", "0"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("Invalid --threshold"));

    let (code, _, stderr) = run(&["--lcov", "x", "--threshold", "inf"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("Invalid --threshold"));

    let (code, _, stderr) = run(&["--bogus"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("Unknown option: --bogus"));
}

#[cfg(unix)]
#[test]
fn unreadable_tracefile_exits_one() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("lib.rs"), "pub fn f() {}\n").unwrap();
    let lcov = dir.path().join("lcov.info");
    fs::write(&lcov, "SF:/nowhere.rs\nDA:1,1\nend_of_record\n").unwrap();
    fs::set_permissions(&lcov, fs::Permissions::from_mode(0o000)).unwrap();

    let (code, _stdout, stderr) = run(&[
        "--lcov",
        lcov.to_str().unwrap(),
        dir.path().to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(stderr.contains("cannot read input"), "stderr: {stderr}");
}

#[test]
fn empty_source_tree_exits_one() {
    let dir = tempfile::tempdir().unwrap();
    let lcov = dir.path().join("lcov.info");
    fs::write(&lcov, "SF:/nowhere.rs\nDA:1,1\nend_of_record\n").unwrap();

    let (code, _stdout, stderr) = run(&[
        "--lcov",
        lcov.to_str().unwrap(),
        dir.path().to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(stderr.contains("no functions found"), "stderr: {stderr}");
}

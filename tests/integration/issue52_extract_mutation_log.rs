//! Issue #52: read-only mutation-log extraction helper tests. The helper
//! normalizes `gh run view --log-failed` output (both ESC and literal caret
//! escapes), emits canonical MISSED/TIMEOUT/UNTRIAGED lines, and can compare
//! extracted mutants with the triage registry at a git ref without writing.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::common::{temp_dir, TempDir};

const MISSED_LINE: &str = "MISSED src/lib.rs:360:26: replace * with + in build_image";
const TIMEOUT_LINE: &str = "TIMEOUT src/pdp.rs:66:11: replace += with *= in strtod_prefix";
const UNTRIAGED_LINE: &str =
    "UNTRIAGED src/api.rs:275:22: replace > with == in CreateSpec::validate";

fn script_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/extract-mutation-log.py")
}

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/mutation-log")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn run_extractor_with_env(
    input: &str,
    args: &[&str],
    cwd: &Path,
    envs: &[(&str, String)],
) -> (i32, String, String) {
    let mut command = Command::new("python3");
    command
        .arg(script_path())
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = command
        .spawn()
        .expect("python3 must be installed to run the mutation-log helper tests");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run_extractor(input: &str, args: &[&str], cwd: &Path) -> (i32, String, String) {
    run_extractor_with_env(input, args, cwd, &[])
}

fn expected_mixed() -> String {
    format!("{MISSED_LINE}\n{TIMEOUT_LINE}\n{UNTRIAGED_LINE}\n")
}

fn registry(equivalent: &str, timeouts: &str) -> String {
    format!(
        "# Mutation triage registry\n\n\
         ## Equivalent mutants\n\n\
         {equivalent}\n\
         ## Timeouts\n\n\
         {timeouts}\n"
    )
}

fn table(file: &str, rows: &[(&str, usize)]) -> String {
    let mut out = format!(
        "### `{file}`\n\n\
         | Mutation | Count | Proof |\n\
         | :--- | ---: | :--- |\n"
    );
    for (mutation, count) in rows {
        out.push_str(&format!("| `{mutation}` | {count} | proof |\n"));
    }
    out.push('\n');
    out
}

fn write_registry(dir: &Path, content: &str) -> PathBuf {
    let path = dir.join("registry.md");
    std::fs::write(&path, content).unwrap();
    path
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git must be installed to run the helper tests");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn commit_registry(repo: &Path, docs: &str) -> String {
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/mutation-triage.md"), docs).unwrap();
    git(repo, &["add", "docs/mutation-triage.md"]);
    git(
        repo,
        &[
            "-c",
            "user.name=rrrdb tests",
            "-c",
            "user.email=tests@example.invalid",
            "commit",
            "-q",
            "-m",
            "registry snapshot",
        ],
    );
    git(repo, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn init_repo(tag: &str) -> TempDir {
    let repo = temp_dir("issue52", tag);
    git(repo.path(), &["init", "-q"]);
    repo
}

#[test]
fn normalizes_ansi_esc_sequences_and_caret_escapes() {
    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let expected = expected_mixed();

    let (code, stdout, stderr) = run_extractor(&fixture("esc.log"), &[], &cwd);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(stdout, expected, "ESC form must normalize identically");

    let (code, stdout, stderr) = run_extractor(&fixture("caret.log"), &[], &cwd);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(stdout, expected, "caret form must normalize identically");
}

#[test]
fn mixed_log_emits_canonical_missed_timeout_and_untriaged_lines() {
    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (code, stdout, stderr) = run_extractor(&fixture("mixed.log"), &[], &cwd);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(stdout, expected_mixed());
    assert!(
        !stdout.contains("in 0s build") && !stdout.contains("in 20s test"),
        "timing suffix must be stripped: {stdout}"
    );
}

#[test]
fn registry_comparison_accepts_line_shift_and_rejects_extra_occurrence() {
    let dir = temp_dir("issue52", "registry_missing_gate");
    let docs = registry(
        &table("src/lib.rs", &[("replace * with + in build_image", 1)]),
        &table("src/pdp.rs", &[("replace += with *= in strtod_prefix", 1)]),
    );
    let registry_path = write_registry(dir.path(), &docs);
    let input = "\
full mutation campaign\tRun\t2026-12-25T03:24:01Z \x1b[36;1mMISSED   src/lib.rs:999:26: replace * with + in build_image in 1s build + 0s test\x1b[0m\n\
full mutation campaign\tRun\t2026-12-25T03:24:02Z ^[[36;1mTIMEOUT  src/pdp.rs:66:11: replace += with *= in strtod_prefix in 0s build + 20s test^[[0m\n\
full mutation campaign\tRun\t2026-12-25T03:24:03Z MISSED   src/pdp.rs:74:11: replace += with *= in strtod_prefix in 0s build + 20s test\n";
    let (code, stdout, stderr) = run_extractor(
        input,
        &["--registry", registry_path.to_str().unwrap()],
        dir.path(),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(
        stdout,
        "\
MISSED src/lib.rs:999:26: replace * with + in build_image\n\
TIMEOUT src/pdp.rs:66:11: replace += with *= in strtod_prefix\n\
MISSED src/pdp.rs:74:11: replace += with *= in strtod_prefix\n\
UNTRIAGED src/pdp.rs:74:11: replace += with *= in strtod_prefix\n"
    );
}

#[test]
fn registry_comparison_handles_escaped_pipe_and_existing_gate_line() {
    let dir = temp_dir("issue52", "registry_pipe");
    let docs = registry(
        &format!(
            "{}{}",
            table("src/lib.rs", &[("replace * with + in build_image", 1)]),
            table(
                "src/api.rs",
                &[("replace \\|\\| with && in DataSourceSpec::validate", 1)],
            ),
        ),
        &table("src/pdp.rs", &[("replace += with *= in strtod_prefix", 1)]),
    );
    let registry_path = write_registry(dir.path(), &docs);
    let input = "\
MISSED   src/api.rs:42:9: replace || with && in DataSourceSpec::validate in 0s build + 0s test\n";
    let (code, stdout, stderr) = run_extractor(
        input,
        &["--registry", registry_path.to_str().unwrap()],
        dir.path(),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout,
        "MISSED src/api.rs:42:9: replace || with && in DataSourceSpec::validate\n"
    );

    let (code, stdout, stderr) = run_extractor(
        &fixture("mixed.log"),
        &["--registry", registry_path.to_str().unwrap()],
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).as_path(),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout,
        expected_mixed(),
        "existing UNTRIAGED line must not be duplicated"
    );
}

#[test]
fn ref_comparison_reads_registry_at_head_sha_without_writing() {
    let repo = init_repo("ref_readonly");
    let lib_docs = registry(
        &table("src/lib.rs", &[("replace * with + in build_image", 1)]),
        "",
    );
    let first = commit_registry(repo.path(), &lib_docs);

    let both_docs = registry(
        &table("src/lib.rs", &[("replace * with + in build_image", 1)]),
        &table("src/pdp.rs", &[("replace += with *= in strtod_prefix", 1)]),
    );
    let _second = commit_registry(repo.path(), &both_docs);

    let input = "\
MISSED   src/lib.rs:360:26: replace * with + in build_image in 0s build + 0s test\n\
TIMEOUT  src/pdp.rs:66:11: replace += with *= in strtod_prefix in 0s build + 20s test\n";

    let status_before = git(repo.path(), &["status", "--porcelain"]);
    let (code, stdout, stderr) = run_extractor(input, &["--ref", &first], repo.path());
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(
        stdout,
        "\
MISSED src/lib.rs:360:26: replace * with + in build_image\n\
TIMEOUT src/pdp.rs:66:11: replace += with *= in strtod_prefix\n\
UNTRIAGED src/pdp.rs:66:11: replace += with *= in strtod_prefix\n"
    );

    let (code, stdout, stderr) = run_extractor(input, &["--ref", "HEAD"], repo.path());
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(
        stdout,
        "\
MISSED src/lib.rs:360:26: replace * with + in build_image\n\
TIMEOUT src/pdp.rs:66:11: replace += with *= in strtod_prefix\n"
    );

    assert_eq!(
        git(repo.path(), &["status", "--porcelain"]),
        status_before,
        "helper must not modify the repository"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("docs/mutation-triage.md")).unwrap(),
        both_docs,
        "working-tree registry must remain untouched"
    );
}

#[test]
fn ref_comparison_falls_back_to_read_only_gh_api_for_nonlocal_sha() {
    let repo = init_repo("ref_remote");
    let bin = temp_dir("issue52", "gh_stub");
    let bin_dir = bin.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let args_path = bin.path().join("gh-args.txt");
    let registry_path = bin.path().join("registry.md");
    std::fs::write(
        &registry_path,
        registry(
            "",
            &table("src/pdp.rs", &[("replace += with *= in strtod_prefix", 1)]),
        ),
    )
    .unwrap();
    let gh_stub = bin_dir.join("gh");
    std::fs::write(
        &gh_stub,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$GH_STUB_ARGS_FILE\"\ncat \"$GH_STUB_REGISTRY_FILE\"\n",
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&gh_stub).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&gh_stub, permissions).unwrap();

    let path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap());
    let envs = [
        ("PATH", path),
        (
            "GH_STUB_ARGS_FILE",
            args_path.to_string_lossy().into_owned(),
        ),
        (
            "GH_STUB_REGISTRY_FILE",
            registry_path.to_string_lossy().into_owned(),
        ),
    ];
    let remote_sha = "0123456789abcdef0123456789abcdef01234567";
    let input = "\
MISSED   src/lib.rs:360:26: replace * with + in build_image in 0s build + 0s test\n\
TIMEOUT  src/pdp.rs:66:11: replace += with *= in strtod_prefix in 0s build + 20s test\n";

    let status_before = git(repo.path(), &["status", "--porcelain"]);
    let (code, stdout, stderr) =
        run_extractor_with_env(input, &["--ref", remote_sha], repo.path(), &envs);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(
        stdout,
        "\
MISSED src/lib.rs:360:26: replace * with + in build_image\n\
TIMEOUT src/pdp.rs:66:11: replace += with *= in strtod_prefix\n\
UNTRIAGED src/lib.rs:360:26: replace * with + in build_image\n"
    );

    let args = std::fs::read_to_string(&args_path).unwrap();
    assert_eq!(
        args,
        format!(
            "api\nrepos/{{owner}}/{{repo}}/contents/docs/mutation-triage.md?ref={remote_sha}\n-H\nAccept: application/vnd.github.raw+json\n"
        ),
        "gh api must be called read-only with the raw content endpoint"
    );
    assert_eq!(
        git(repo.path(), &["status", "--porcelain"]),
        status_before,
        "helper must not modify the repository"
    );
}

#[test]
fn invalid_registry_returns_error_exit() {
    let dir = temp_dir("issue52", "invalid_registry");
    let docs = registry(
        &table("src/lib.rs", &[("replace * with + in build_image", 0)]),
        "",
    );
    let registry_path = write_registry(dir.path(), &docs);
    let (code, stdout, stderr) = run_extractor(
        "",
        &["--registry", registry_path.to_str().unwrap()],
        dir.path(),
    );
    assert_eq!(code, 2, "invalid registry must error, stderr: {stderr}");
    assert!(stdout.is_empty(), "unexpected stdout: {stdout}");
    assert!(
        stderr.contains("invalid registry"),
        "unexpected stderr: {stderr}"
    );
}

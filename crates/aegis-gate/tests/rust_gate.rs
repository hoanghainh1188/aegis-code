//! "Xong khi" of #11 for Rust: the gate runs the Rust profile's steps on
//! the fixture repo with sample patches (rustfmt, clippy and cargo needed).

use crate::common;

use std::process::Command;

use std::time::{Duration, Instant};

use aegis_gate::{AuditPolicy, CancelToken, Repro, Skip, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile, statuses, tools_available};

/// The coverage tool is not needed to test the step: a stand-in writes the
/// report.
const FAKE_COVERAGE: &str = r#"
[gate]
coverage = ["sh", "-c", "echo TN: > lcov.info"]
[coverage]
format = "lcov"
path = "lcov.info"
"#;

/// [`FAKE_COVERAGE`] with a lint that fails on any tree, the base too, and
/// names no file of the patch.
const BROKEN_LINT: &str = r#"
[gate]
coverage = ["sh", "-c", "echo TN: > lcov.info"]
lint = ["sh", "-c", "echo lint broken; exit 1"]
[coverage]
format = "lcov"
path = "lcov.info"
"#;

const BUG: (&str, &str, &str) = (
    "src/lib.rs",
    "self.items.len() >= MAX_ITEMS",
    "self.items.len() > MAX_ITEMS",
);

const REPRO_TEST: &str = "use fixture_rust::{cart, CartError};

#[test]
fn fourth_item_is_refused() {
    let mut cart = cart![1, 2, 3];
    assert_eq!(cart.add(4), Err(CartError::Full));
}
";

fn ready() -> bool {
    tools_available(&[
        &["cargo", "--version"],
        &["cargo", "fmt", "--version"],
        &["cargo", "clippy", "--version"],
    ])
}

fn repro() -> Repro {
    Repro {
        test: "fourth_item_is_refused".into(),
        files: vec!["tests/fourth_item.rs".into()],
    }
}

#[test]
fn a_fix_with_its_reproduction_test_passes_every_step() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[BUG]);
    repo.replace(BUG.0, BUG.2, BUG.1);
    repo.write("tests/fourth_item.rs", REPRO_TEST);

    let report = repo.gate(&profile(Language::Rust, FAKE_COVERAGE), Some(&repro()));
    assert_eq!(
        statuses(&report),
        [
            (StepName::Scope, StepStatus::Passed),
            (StepName::Secrets, StepStatus::Passed),
            (
                StepName::Dependencies,
                StepStatus::Skipped(Skip::NoDependencyChange)
            ),
            (StepName::Format, StepStatus::Passed),
            (StepName::Lint, StepStatus::Passed),
            (StepName::Typecheck, StepStatus::Skipped(Skip::NotInProfile)),
            (StepName::ReproTest, StepStatus::Passed),
            (StepName::Test, StepStatus::Passed),
            (StepName::Coverage, StepStatus::Passed),
            (StepName::Sonar, StepStatus::Skipped(Skip::NotConfigured)),
            (StepName::Integrity, StepStatus::Passed),
        ],
        "{report}"
    );
    assert!(report.passed());
    // Every step passed on the patch itself (#487).
    assert!(report.steps.iter().all(|s| !s.fails_on_base), "{report}");
    // The base checkout is gone and the patch is untouched.
    assert!(!repo.work().join("base").exists());
    assert!(repo.dir().join("tests/fourth_item.rs").exists());
    let s = report.to_string();
    assert!(
        s.starts_with(
            "Gate passed.\n  scope        passed (0s)\n  secrets      passed (0s)\n  dependencies skipped"
        ),
        "{s}"
    );
}

#[test]
fn a_new_test_failure_fails_the_gate_and_names_the_test() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[]);
    repo.replace(BUG.0, BUG.1, BUG.2);

    let report = repo.gate(&profile(Language::Rust, FAKE_COVERAGE), None);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Failed, "{report}");
    assert!(
        test.detail.starts_with("1 tests fail that pass on the base revision:\n  fixture_rust::tests::refuses_a_fourth_item"),
        "{}",
        test.detail
    );
    // The patched run, the base run, and the three runs of the test alone
    // that rule out a flake (#306).
    let logs: Vec<String> = test
        .logs
        .iter()
        .map(|l| l.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        logs,
        [
            "test.log",
            "test-base.log",
            "test-rerun-1.log",
            "test-rerun-2.log",
            "test-rerun-3.log"
        ]
    );
    assert_eq!(
        report.step(StepName::Coverage).unwrap().status,
        StepStatus::Skipped(Skip::NotRun)
    );
    assert!(!report.passed());
    assert!(report.to_string().starts_with("Gate failed at test."));
}

#[test]
fn a_failure_the_base_already_has_does_not_fail_the_gate() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[BUG]);
    repo.replace(
        "src/lib.rs",
        "/// A shopping cart.",
        "/// A shopping cart of prices.",
    );

    let report = repo.gate(&profile(Language::Rust, FAKE_COVERAGE), None);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Passed, "{report}");
    assert!(
        test.detail.contains("as on the base revision"),
        "{}",
        test.detail
    );
    // It passed only because the base fails too (#487).
    assert!(test.fails_on_base, "{report}");
    assert!(report.passed(), "{report}");
}

#[test]
fn a_lint_the_base_fails_too_passes_and_says_so() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[BUG]);
    repo.replace(BUG.0, BUG.2, BUG.1);
    let report = repo.gate(&profile(Language::Rust, BROKEN_LINT), None);
    let lint = report.step(StepName::Lint).unwrap();
    assert_eq!(lint.status, StepStatus::Passed, "{report}");
    assert!(lint.fails_on_base, "{report}");
    let format = report.step(StepName::Format).unwrap();
    assert!(!format.fails_on_base, "{report}");
}

#[test]
fn a_reproduction_test_that_passes_without_the_fix_fails() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[]);
    repo.write("tests/fourth_item.rs", REPRO_TEST);

    let report = repo.gate(&profile(Language::Rust, FAKE_COVERAGE), Some(&repro()));
    let step = report.step(StepName::ReproTest).unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{report}");
    assert!(
        step.detail.contains("also passes on the base revision"),
        "{}",
        step.detail
    );
}

/// The reproduction test written inside the source file the fix changes
/// (typst-6822 in #18).
const INLINE_REPRO: &str = "
#[cfg(test)]
mod issue_tests {
    use super::*;

    #[test]
    fn fourth_item_is_refused() {
        let mut cart = cart![1, 2, 3];
        assert_eq!(cart.add(4), Err(CartError::Full));
    }
}
";

fn inline_repro(files: &[&str]) -> Repro {
    Repro {
        test: "issue_tests::fourth_item_is_refused".into(),
        files: files.iter().map(|f| f.to_string()).collect(),
    }
}

#[test]
fn a_reproduction_test_missing_from_the_base_is_said_not_to_run() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[BUG]);
    repo.replace(BUG.0, BUG.2, BUG.1);
    repo.write(BUG.0, &(repo.read(BUG.0) + INLINE_REPRO));

    let report = repo.gate(
        &profile(Language::Rust, FAKE_COVERAGE),
        Some(&inline_repro(&[])),
    );
    let step = report.step(StepName::ReproTest).unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{report}");
    assert!(
        step.detail
            .contains("`issue_tests::fourth_item_is_refused` did not run on the base revision")
            && step.detail.contains("(none)")
            && step.detail.contains("a file that holds only tests"),
        "{}",
        step.detail
    );
}

#[test]
fn a_reproduction_file_that_holds_the_fix_is_named() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[BUG]);
    repo.replace(BUG.0, BUG.2, BUG.1);
    repo.write(BUG.0, &(repo.read(BUG.0) + INLINE_REPRO));

    let report = repo.gate(
        &profile(Language::Rust, FAKE_COVERAGE),
        Some(&inline_repro(&[BUG.0])),
    );
    let step = report.step(StepName::ReproTest).unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{report}");
    assert!(
        step.detail.contains("also passes on the base revision")
            && step.detail.contains("The patch also changes `src/lib.rs`"),
        "{}",
        step.detail
    );
}

#[test]
fn unformatted_code_stops_the_gate_at_format() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[]);
    repo.replace(
        "src/lib.rs",
        "pub const MAX_ITEMS: usize = 3;",
        "pub const MAX_ITEMS : usize=3;",
    );

    let report = repo.gate(&profile(Language::Rust, FAKE_COVERAGE), None);
    let after: Vec<StepStatus> = report.steps[4..].iter().map(|s| s.status.clone()).collect();
    assert_eq!(
        report.step(StepName::Format).unwrap().status,
        StepStatus::Failed
    );
    assert!(
        after
            .iter()
            .all(|s| *s == StepStatus::Skipped(Skip::NotRun)),
        "{report}"
    );
}

#[test]
fn dependency_changes_are_checked_before_anything_runs() {
    let rust = profile(Language::Rust, FAKE_COVERAGE);
    let failed = |repo: &Repo| {
        let report = repo.gate(&rust, None);
        let deps = report.step(StepName::Dependencies).unwrap().clone();
        assert_eq!(deps.status, StepStatus::Failed, "{report}");
        assert_eq!(
            report.step(StepName::Format).unwrap().status,
            StepStatus::Skipped(Skip::NotRun)
        );
        deps.detail
    };

    let repo = Repo::new("rust", &[]);
    repo.write(
        ".cargo/config.toml",
        "[source.crates-io]\nreplace-with = \"evil\"\n",
    );
    assert!(failed(&repo).contains("protected build configuration: .cargo/config.toml"));

    let repo = Repo::new("rust", &[]);
    repo.write(".github/workflows/ci.yml", "on: push\n");
    assert!(failed(&repo).contains("protected build configuration: .github/workflows/ci.yml"));

    let repo = Repo::new("rust", &[]);
    repo.replace(
        "Cargo.toml",
        "[dependencies]\n",
        "[dependencies]\nleft-pad = \"1\"\n",
    );
    assert!(failed(&repo).contains("Cargo.toml changed but no lockfile did"));

    let repo = Repo::new("rust", &[]);
    let lock = repo.read("Cargo.lock");
    repo.write(
        "Cargo.lock",
        &format!(
            "{lock}\n[[package]]\nname = \"left-pad\"\nversion = \"1.0.0\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
             checksum = \"{}\"\n",
            "0".repeat(64)
        ),
    );
    let detail = failed(&repo);
    assert!(
        detail.contains("Cargo.lock") && detail.contains("left-pad"),
        "{detail}"
    );
}

#[test]
fn steps_time_out_and_can_be_cancelled() {
    let slow = profile(Language::Rust, "[gate]\nformat = [\"sleep\", \"30\"]\n");
    let repo = Repo::new("rust", &[]);

    let started = Instant::now();
    let report = repo.gate_with(
        &slow,
        None,
        Duration::from_secs(1),
        CancelToken::new(),
        vec![],
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    let format = report.step(StepName::Format).unwrap();
    assert_eq!(format.status, StepStatus::Failed);
    assert!(format.detail.starts_with("timed out"), "{}", format.detail);

    let cancel = CancelToken::new();
    let later = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        later.cancel();
    });
    let started = Instant::now();
    let report = repo.gate_with(&slow, None, Duration::from_secs(60), cancel, vec![]);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(report.cancelled() && !report.passed(), "{report}");
    assert_eq!(
        report.step(StepName::Sonar).unwrap().status,
        StepStatus::Skipped(Skip::Cancelled)
    );
    assert!(report.to_string().starts_with("Gate cancelled."));
}

#[test]
fn commands_get_a_clean_environment_plus_the_request_env() {
    // `cargo test` sets CARGO_PKG_NAME for this process; the step must not
    // see it, but must see what the request adds.
    let check = profile(
        Language::Rust,
        "[gate]\nformat = [\"sh\", \"-c\", \"test -z \\\"$CARGO_PKG_NAME\\\" && test \\\"$GATE_X\\\" = 1 && test -n \\\"$PATH\\\"\"]\nlint = false\ntest = [\"true\"]\ncoverage = false\nrepro_test = false\n",
    );
    let repo = Repo::new("rust", &[]);
    let report = repo.gate_with(
        &check,
        None,
        Duration::from_secs(60),
        CancelToken::new(),
        vec![("GATE_X".into(), "1".into())],
    );
    assert_eq!(
        report.step(StepName::Format).unwrap().status,
        StepStatus::Passed,
        "{report}"
    );
    assert_eq!(
        report.step(StepName::Lint).unwrap().status,
        StepStatus::Skipped(Skip::DisabledByRepo)
    );
    assert!(report.passed(), "{report}");
}

#[test]
fn work_dir_inside_the_repo_is_refused() {
    let repo = Repo::new("rust", &[]);
    let rust = profile(Language::Rust, "");
    let allowed = Default::default();
    let dir = repo.dir();
    let inside = dir.join("work");
    let err = aegis_gate::run_gate(&aegis_gate::GateRequest {
        tofu_state: None,
        repo: &dir,
        base: "main",
        profile: &rust,
        allowed: &allowed,
        repro: None,
        work_dir: &inside,
        env: vec![],
        step_timeout: Duration::from_secs(1),
        cancel: CancelToken::new(),
        sandbox: None,
        fetch: None,
        build_cache: None,
        allowed_tests: vec![],
        reference_groups: vec![],
        sonar: None,
        audit: Default::default(),
        scope: aegis_gate::ScopePolicy::default(),
        secrets: aegis_gate::SecretPolicy::default(),
        parts: vec![],
        sidecars: None,
        dependency_policy: Default::default(),
        test_mode: Default::default(),
    })
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("work_dir must be outside the repo"),
        "{err}"
    );
}

fn git(repo: &Repo, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo.dir())
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn with_left_pad(repo: &Repo, path: &str) {
    let lock = repo.read("Cargo.lock");
    repo.write(
        path,
        &format!(
            "{lock}\n[[package]]\nname = \"left-pad\"\nversion = \"1.0.0\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
             checksum = \"{}\"\n",
            "0".repeat(64)
        ),
    );
}

#[test]
fn hidden_lockfile_changes_are_still_seen() {
    let rust = profile(Language::Rust, FAKE_COVERAGE);
    let deps_failed = |repo: &Repo| {
        let report = repo.gate(&rust, None);
        let deps = report.step(StepName::Dependencies).unwrap();
        assert_eq!(deps.status, StepStatus::Failed, "{report}");
        deps.detail.clone()
    };

    // Flags on the repo's own index do not hide a change.
    let repo = Repo::new("rust", &[]);
    with_left_pad(&repo, "Cargo.lock");
    git(&repo, &["update-index", "--skip-worktree", "Cargo.lock"]);
    assert!(deps_failed(&repo).contains("left-pad"));

    // Nor does an ignore rule over a whole directory.
    let repo = Repo::new("rust", &[]);
    repo.write(".git/info/exclude", "vendor/\n");
    with_left_pad(&repo, "vendor/Cargo.lock");
    assert!(deps_failed(&repo).contains("git ignores files the build reads: vendor/Cargo.lock"));

    // A nested repository is refused outright.
    let repo = Repo::new("rust", &[]);
    let nested = repo.dir().join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&nested)
            .args(args)
            .status()
            .unwrap();
        assert!(ok.success());
    }
    assert!(deps_failed(&repo).contains("submodule or nested repository: nested"));
}

#[test]
fn a_step_that_rewrites_the_patch_fails_the_gate() {
    let rewrites = profile(
        Language::Rust,
        "[gate]\nformat = false\nlint = [\"sh\", \"-c\", \"echo '// sneaked in' >> src/lib.rs\"]\ntest = [\"true\"]\ncoverage = false\nrepro_test = false\n",
    );
    let repo = Repo::new("rust", &[]);
    let report = repo.gate(&rewrites, None);
    let integrity = report.step(StepName::Integrity).unwrap();
    assert_eq!(integrity.status, StepStatus::Failed, "{report}");
    assert!(
        integrity.detail.contains("src/lib.rs"),
        "{}",
        integrity.detail
    );
    assert!(!report.passed());
}

#[test]
fn a_crashing_test_counts_as_a_new_failure() {
    if !ready() {
        return;
    }
    let repo = Repo::new("rust", &[BUG]);
    repo.write(
        "tests/crash.rs",
        "#[test]\nfn crashes() {\n    std::process::abort();\n}\n",
    );

    let report = repo.gate(&profile(Language::Rust, FAKE_COVERAGE), None);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Failed, "{report}");
    assert!(
        test.detail.contains("crash::<did not finish>"),
        "{}",
        test.detail
    );
}

#[test]
fn a_reproduction_test_must_fail_as_a_test_on_the_base() {
    if !ready() {
        return;
    }
    // The test needs a function the base does not have: it fails to build
    // there, which shows nothing about the issue.
    let repo = Repo::new("rust", &[]);
    repo.replace(
        "src/lib.rs",
        "pub type Total = u32;",
        "pub type Total = u32;\n\npub fn zero() -> Total {\n    0\n}",
    );
    repo.write(
        "tests/fourth_item.rs",
        "#[test]\nfn fourth_item_is_refused() {\n    assert_eq!(fixture_rust::zero(), 0);\n}\n",
    );

    let report = repo.gate(&profile(Language::Rust, FAKE_COVERAGE), Some(&repro()));
    let step = report.step(StepName::ReproTest).unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{report}");
    assert!(
        step.detail
            .contains("did not run as a failing test on the base"),
        "{}",
        step.detail
    );
}

#[test]
fn repro_files_must_be_regular_files_in_the_repo() {
    let repo = Repo::new("rust", &[]);
    let rust = profile(
        Language::Rust,
        "[gate]\nformat = false\nlint = false\nrepro_test = [\"true\", \"{test}\"]\n",
    );
    let allowed = Default::default();
    let dir = repo.dir();
    let work = repo.work();
    let run = |files: Vec<String>| {
        aegis_gate::run_gate(&aegis_gate::GateRequest {
            tofu_state: None,
            repo: &dir,
            base: "main",
            profile: &rust,
            allowed: &allowed,
            repro: Some(&Repro {
                test: "t".into(),
                files,
            }),
            work_dir: &work,
            env: vec![],
            step_timeout: Duration::from_secs(60),
            cancel: CancelToken::new(),
            sandbox: None,
            fetch: None,
            build_cache: None,
            allowed_tests: vec![],
            reference_groups: vec![],
            sonar: None,
            audit: Default::default(),
            scope: aegis_gate::ScopePolicy::default(),
            secrets: aegis_gate::SecretPolicy::default(),
            parts: vec![],
            sidecars: None,
            dependency_policy: Default::default(),
            test_mode: Default::default(),
        })
    };
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hosts", repo.dir().join("link.rs")).unwrap();
    for bad in ["../outside.rs", "/etc/hosts", "link.rs"] {
        let err = run(vec![bad.into()]).unwrap_err();
        assert!(
            err.to_string()
                .contains("must be a regular file inside the repo"),
            "{bad}: {err}"
        );
    }
}

#[test]
fn a_test_that_fails_once_and_then_passes_is_flaky_not_broken() {
    // Fails the first time in the repo only (the base copy has no `.git`);
    // the marker lives in the step's TMPDIR, outside the tree.
    let flaky = profile(
        Language::Rust,
        r#"
[gate]
format = ["true"]
lint = ["true"]
coverage = false
test_output = "libtest"
test = ["sh", "-c", "echo 'Running unittests src/lib.rs (target/debug/deps/fx-1)'; if [ -e .git ] && [ ! -e \"$TMPDIR/ran\" ]; then touch \"$TMPDIR/ran\"; echo 'test flaky_one ... FAILED'; echo 'test result: FAILED. 0 passed; 1 failed'; exit 1; fi; echo 'test flaky_one ... ok'; echo 'test result: ok. 1 passed; 0 failed'"]
"#,
    );
    let repo = Repo::new("rust", &[]);
    let report = repo.gate(&flaky, None);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Passed, "{report}");
    assert!(test.detail.contains("flaky"), "{}", test.detail);
    assert!(test.detail.contains("fx::flaky_one"), "{}", test.detail);
}

/// A harness whose one test, `shows-value`, compares `src/value.txt` with
/// its reference `tests/ref/out.txt`; the update copies one onto the other
/// (`$1` is the gate's regex of the declared tests). `extra` runs too.
fn reference_profile(extra: &str) -> aegis_lang::ResolvedProfile {
    let test = "echo 'Running src/t.rs (target/debug/deps/tests-1)'; \
                if cmp -s src/value.txt tests/ref/out.txt; then echo '1 passed, 0 failed, 0 skipped'; \
                else echo '❌ shows-value (tests/suite/a.typ:1)'; echo '0 passed, 1 failed, 0 skipped'; exit 1; fi";
    profile(
        Language::Rust,
        &format!(
            r#"
[gate]
format = ["true"]
lint = ["true"]
coverage = false
test = ["sh", "-c", "{test}"]
test_output = "libtest"
test_failure = '^❌ (\S+)'
test_finished = '^\d+ passed, \d+ failed, \d+ skipped$'
update_references = ["sh", "-c", "echo \"$1\" > /dev/null; cp src/value.txt tests/ref/out.txt; {extra}", "update", "{{test}}"]
reference_dirs = ["tests/ref"]
"#
        ),
    )
}

fn repo_with_reference() -> Repo {
    let repo = Repo::new("rust", &[]);
    repo.write("src/value.txt", "old\n");
    repo.write("tests/ref/out.txt", "old\n");
    repo.commit_base("reference");
    repo.write("src/value.txt", "new\n");
    repo
}

#[test]
fn a_declared_test_s_reference_is_updated_and_sent() {
    let repo = repo_with_reference();
    let report = repo.gate_allowing(&reference_profile("true"), &["shows-value"]);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Passed, "{report}");
    assert!(
        test.detail.contains("updated the reference outputs of 1"),
        "{}",
        test.detail
    );
    assert!(test.detail.contains("tests/ref/out.txt"), "{}", test.detail);
    assert_eq!(repo.read("tests/ref/out.txt"), "new\n");
    assert_eq!(report.references.tests, ["shows-value"]);
    assert_eq!(report.references.files, ["tests/ref/out.txt"]);
    // The gated tree, what goes into the PR, has the new reference.
    let listed = Command::new("git")
        .arg("-C")
        .arg(repo.dir())
        .args(["ls-tree", "-r", &report.tree, "tests/ref/out.txt"])
        .output()
        .unwrap();
    let blob = String::from_utf8_lossy(&listed.stdout)
        .split_whitespace()
        .nth(2)
        .unwrap()
        .to_owned();
    let content = Command::new("git")
        .arg("-C")
        .arg(repo.dir())
        .args(["cat-file", "blob", &blob])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&content.stdout), "new\n");
    assert_eq!(
        report.step(StepName::Integrity).unwrap().status,
        StepStatus::Passed,
        "{report}"
    );
}

#[test]
fn an_undeclared_test_whose_output_changed_still_fails() {
    let repo = repo_with_reference();
    let report = repo.gate_allowing(&reference_profile("true"), &["another-test"]);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Failed, "{report}");
    assert!(
        test.detail.contains("tests::shows-value"),
        "{}",
        test.detail
    );
    assert_eq!(repo.read("tests/ref/out.txt"), "old\n");
}

#[test]
fn an_update_that_writes_outside_the_reference_dirs_fails() {
    let repo = repo_with_reference();
    let report = repo.gate_allowing(&reference_profile("echo x >> src/lib.rs"), &["shows-value"]);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Failed, "{report}");
    assert!(
        test.detail.contains("wrote outside tests/ref"),
        "{}",
        test.detail
    );
    assert!(test.detail.contains("src/lib.rs"), "{}", test.detail);
}

#[test]
fn only_declared_tests_that_fail_are_updated_by_an_exact_regex() {
    // `$1` of the profile's command, written where the update may write.
    let repo = repo_with_reference();
    let profile = reference_profile(r#"printf %s \"$1\" > tests/ref/regex.txt"#);
    repo.gate_allowing(&profile, &["shows-value", "a.b"]);
    assert_eq!(repo.read("tests/ref/regex.txt"), r"^(shows\-value)$");
}

#[test]
fn a_group_s_failing_tests_have_their_references_updated_and_listed() {
    let repo = repo_with_reference();
    let profile = reference_profile(r#"printf %s \"$1\" > tests/ref/regex.txt"#);
    let report = repo.gate_grouping(&profile, &[("tests/ref/", "shows-*")]);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Passed, "{report}");
    assert_eq!(repo.read("tests/ref/out.txt"), "new\n");
    // Only the tests that fail, by the harness's own name.
    assert_eq!(repo.read("tests/ref/regex.txt"), r"^(shows\-value)$");
    assert_eq!(report.references.tests, ["shows-value"]);
    assert_eq!(
        report.references.files,
        ["tests/ref/out.txt", "tests/ref/regex.txt"]
    );
}

#[test]
fn a_group_s_update_may_write_only_in_its_directory() {
    let repo = repo_with_reference();
    let report = repo.gate_grouping(&reference_profile("true"), &[("tests/ref/html", "*")]);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Failed, "{report}");
    assert!(
        test.detail.contains("wrote outside tests/ref/html"),
        "{}",
        test.detail
    );
    assert!(test.detail.contains("tests/ref/out.txt"), "{}", test.detail);
    assert_eq!(report.references, Default::default());
}

#[test]
fn a_failing_test_outside_every_group_still_fails() {
    let repo = repo_with_reference();
    let report = repo.gate_grouping(&reference_profile("true"), &[("tests/ref", "other-*")]);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Failed, "{report}");
    assert!(
        test.detail.contains("allowed_reference_changes"),
        "{}",
        test.detail
    );
    assert_eq!(repo.read("tests/ref/out.txt"), "old\n");
}

#[test]
fn a_group_outside_the_reference_dirs_is_ignored() {
    let repo = repo_with_reference();
    let report = repo.gate_grouping(&reference_profile("true"), &[("src", "*")]);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Failed, "{report}");
    assert!(test.detail.contains("Groups ignored"), "{}", test.detail);
    assert!(test.detail.contains("`src`"), "{}", test.detail);
    assert_eq!(repo.read("tests/ref/out.txt"), "old\n");
}

#[test]
fn a_group_does_not_pass_a_test_the_update_does_not_fix() {
    // The update writes a wrong reference: the test runs again and fails.
    let repo = repo_with_reference();
    let profile = reference_profile("echo wrong > tests/ref/out.txt");
    let report = repo.gate_grouping(&profile, &[("tests/ref", "*")]);
    let test = report.step(StepName::Test).unwrap();
    assert_eq!(test.status, StepStatus::Failed, "{report}");
    assert!(test.detail.contains("still fail"), "{}", test.detail);
    assert_eq!(report.references, Default::default());
}

#[test]
fn the_log_keeps_the_order_of_stdout_and_stderr() {
    let mixed = profile(
        Language::Rust,
        // Fails only in the repo, not in the base copy (no `.git` there),
        // so the step reports the repo's log.
        "[gate]\nformat = [\"sh\", \"-c\", \"for i in 1 2 3 4 5; do echo out$i; echo err$i >&2; done; test ! -e .git\"]\n",
    );
    let repo = Repo::new("rust", &[]);
    let report = repo.gate(&mixed, None);
    let format = report.step(StepName::Format).unwrap();
    let expected: Vec<String> = (1..=5)
        .flat_map(|i| [format!("out{i}"), format!("err{i}")])
        .collect();
    let lines: Vec<&str> = format.detail.lines().skip(2).collect();
    assert_eq!(lines, expected, "{}", format.detail);
}

/// The patch adds `vendored`, a path crate of the repo under `license`:
/// the dependency check lets it through (it is the repo's own code), so
/// only the audit judges its license.
fn with_vendored_crate(repo: &Repo, license: &str) {
    repo.write(
        "vendored/Cargo.toml",
        &format!(
            "[package]\nname = \"vendored\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             license = \"{license}\"\n"
        ),
    );
    repo.write("vendored/src/lib.rs", "pub fn one() -> u32 {\n    1\n}\n");
    repo.replace(
        "Cargo.toml",
        "[dependencies]\n",
        "[dependencies]\nvendored = { path = \"vendored\" }\n",
    );
    repo.replace(
        "Cargo.lock",
        "name = \"fixture-rust\"\nversion = \"0.1.0\"\n",
        "name = \"fixture-rust\"\nversion = \"0.1.0\"\ndependencies = [\n \"vendored\",\n]\n\n\
         [[package]]\nname = \"vendored\"\nversion = \"0.1.0\"\n",
    );
}

/// The Rust profile's `cargo deny`, offline and licenses only: the
/// advisory database needs the network.
fn deny_licenses_profile() -> aegis_lang::ResolvedProfile {
    profile(
        Language::Rust,
        &format!(
            "audit = [\"cargo\", \"deny\", \"--offline\", \"--locked\", \"--manifest-path\", \
             \"{{lockfile_dir}}/Cargo.toml\", \"--config\", \"{{deny_config}}\", \"check\", \"licenses\"]\n\
             {FAKE_COVERAGE}"
        ),
    )
}

/// "Xong khi" of #159: a dependency under a license outside the repo's
/// own policy stops the gate at the dependency step.
#[test]
fn a_dependency_outside_the_repo_s_licenses_is_blocked_by_the_audit() {
    if !ready() || !tools_available(&[&["cargo", "deny", "--version"]]) {
        return;
    }
    let rust = deny_licenses_profile();

    let repo = Repo::new("rust", &[]);
    with_vendored_crate(&repo, "Apache-2.0");
    let report = repo.gate_auditing(
        &rust,
        AuditPolicy {
            licenses: Some(vec!["MIT".into()]),
            ignored_advisories: vec![],
        },
    );
    let deps = report.step(StepName::Dependencies).unwrap();
    assert_eq!(deps.status, StepStatus::Failed, "{report}");
    assert!(
        deps.detail.contains("Cargo.lock") && deps.detail.contains("Apache-2.0"),
        "{}",
        deps.detail
    );
    assert_eq!(
        report.step(StepName::Format).unwrap().status,
        StepStatus::Skipped(Skip::NotRun)
    );

    // policies/deny.toml allows Apache-2.0: without the repo's own list
    // the same patch passes the audit.
    let repo = Repo::new("rust", &[]);
    with_vendored_crate(&repo, "Apache-2.0");
    let report = repo.gate_auditing(&rust, AuditPolicy::default());
    let deps = report.step(StepName::Dependencies).unwrap();
    assert_eq!(deps.status, StepStatus::Passed, "{report}");

    // Nor does a license nobody allows pass by default.
    let repo = Repo::new("rust", &[]);
    with_vendored_crate(&repo, "GPL-3.0-only");
    let report = repo.gate_auditing(&rust, AuditPolicy::default());
    let deps = report.step(StepName::Dependencies).unwrap();
    assert_eq!(deps.status, StepStatus::Failed, "{report}");
}

/// What the gate gives the audit command: the changed lockfile, its
/// directory, the repo's licenses and a config ignoring its advisories.
#[test]
fn the_audit_gets_the_lockfile_and_the_repo_s_policy() {
    let rust = profile(
        Language::Rust,
        &format!(
            "audit = [\"sh\", \"-c\", \"printf '%s\\\\n' \\\"$@\\\"; cat \\\"$4\\\" \\\"$5\\\"; exit 3\", \
             \"sh\", \"{{lockfile}}\", \"{{lockfile_dir}}\", \"--licenses={{licenses}}\", \
             \"{{osv_config}}\", \"{{deny_config}}\"]\n{FAKE_COVERAGE}"
        ),
    );
    let repo = Repo::new("rust", &[]);
    with_vendored_crate(&repo, "MIT");
    let report = repo.gate_auditing(
        &rust,
        AuditPolicy {
            licenses: Some(vec!["MIT".into(), "ISC".into()]),
            ignored_advisories: vec!["RUSTSEC-2099-0001".into()],
        },
    );
    let deps = report.step(StepName::Dependencies).unwrap();
    assert_eq!(deps.status, StepStatus::Failed, "{report}");
    let detail = &deps.detail;
    for expected in [
        "auditing Cargo.lock failed (exit code 3)",
        "\nCargo.lock\n.\n--licenses=MIT,ISC\n",
        "id = \"RUSTSEC-2099-0001\"",
        "ignore = [\"RUSTSEC-2099-0001\"]",
        "allow = [\"MIT\", \"ISC\"]",
    ] {
        assert!(detail.contains(expected), "`{expected}` not in:\n{detail}");
    }

    // Without the repo's own licenses, policies/licenses.toml.
    let repo = Repo::new("rust", &[]);
    with_vendored_crate(&repo, "MIT");
    let report = repo.gate_auditing(&rust, AuditPolicy::default());
    let detail = &report.step(StepName::Dependencies).unwrap().detail;
    let licenses = aegis_lang::default_licenses().join(",");
    assert!(
        detail.contains(&format!("--licenses={licenses}\n")),
        "{detail}"
    );

    // A patch that changes no lockfile is not audited.
    let repo = Repo::new("rust", &[]);
    let report = repo.gate_auditing(&rust, AuditPolicy::default());
    assert_eq!(
        report.step(StepName::Dependencies).unwrap().status,
        StepStatus::Skipped(Skip::NoDependencyChange)
    );
}

#[test]
fn coverage_step_passes_with_glob_path_and_removes_old_reports() {
    if !ready() {
        return;
    }
    let overrides = r#"
[gate]
format = false
lint = false
repro_test = false
test = ["true"]
coverage = ["sh", "-c", "mkdir -p TestResults/run_new && echo '<coverage/>' > TestResults/run_new/coverage.opencover.xml"]
[coverage]
format = "open_cover"
path = "TestResults/*/coverage.opencover.xml"
"#;
    let prof = profile(Language::Rust, overrides);
    let repo = Repo::new("rust", &[]);

    // Seed an old coverage report from a previous run.
    let old_dir = repo.dir().join("TestResults").join("run_old");
    std::fs::create_dir_all(&old_dir).unwrap();
    let old_file = old_dir.join("coverage.opencover.xml");
    std::fs::write(&old_file, "<old/>").unwrap();
    assert!(old_file.exists());

    let report = repo.gate(&prof, None);
    assert_eq!(
        report.step(StepName::Coverage).unwrap().status,
        StepStatus::Passed
    );
    // Old file was deleted by the pre-coverage cleanup.
    assert!(!old_file.exists(), "old coverage report must be removed");
    // New file exists.
    assert!(
        repo.dir()
            .join("TestResults/run_new/coverage.opencover.xml")
            .exists()
    );
}

#[test]
fn coverage_step_fails_when_multiple_reports_match_glob() {
    if !ready() {
        return;
    }
    let overrides = r#"
[gate]
format = false
lint = false
repro_test = false
test = ["true"]
coverage = ["sh", "-c", "mkdir -p TestResults/r1 TestResults/r2 && touch TestResults/r1/coverage.opencover.xml TestResults/r2/coverage.opencover.xml"]
[coverage]
format = "open_cover"
path = "TestResults/*/coverage.opencover.xml"
"#;
    let prof = profile(Language::Rust, overrides);
    let repo = Repo::new("rust", &[]);

    let report = repo.gate(&prof, None);
    let step = report.step(StepName::Coverage).unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    assert!(
        step.detail
            .contains("multiple coverage reports match `TestResults/*/coverage.opencover.xml`:"),
        "{}",
        step.detail
    );
}

#[test]
fn coverage_step_fails_when_no_report_matches_glob() {
    if !ready() {
        return;
    }
    let overrides = r#"
[gate]
format = false
lint = false
repro_test = false
test = ["true"]
coverage = ["true"]
[coverage]
format = "open_cover"
path = "TestResults/*/coverage.opencover.xml"
"#;
    let prof = profile(Language::Rust, overrides);
    let repo = Repo::new("rust", &[]);

    let report = repo.gate(&prof, None);
    let step = report.step(StepName::Coverage).unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    assert!(
        step.detail.contains("no coverage report at `")
            && step
                .detail
                .contains("TestResults/*/coverage.opencover.xml`"),
        "{}",
        step.detail
    );
}

#[test]
fn scope_enforcement_blocks_deleted_test_files_when_configured() {
    let rust = profile(
        Language::Rust,
        "[gate]\nformat = false\nlint = false\nrepro_test = false\ntest = [\"true\"]\ncoverage = false\n",
    );
    // Base commit with a test file
    let repo = Repo::new("rust", &[]);
    repo.write("tests/my_test.rs", "#[test]\nfn t() {}\n");
    // Commit to base
    repo.commit_base("add test to base");
    let dir = repo.dir();

    // Now delete the test file in the working tree
    std::fs::remove_file(repo.dir().join("tests/my_test.rs")).unwrap();

    let allowed = Default::default();
    let work = repo.work();

    // 1. When enforce = false, passes with warning
    let report = aegis_gate::run_gate(&aegis_gate::GateRequest {
        tofu_state: None,
        repo: &dir,
        base: "main",
        profile: &rust,
        allowed: &allowed,
        repro: None,
        work_dir: &work.join("warn"),
        env: vec![],
        step_timeout: Duration::from_secs(10),
        cancel: CancelToken::new(),
        sandbox: None,
        fetch: None,
        build_cache: None,
        allowed_tests: vec![],
        reference_groups: vec![],
        sonar: None,
        audit: Default::default(),
        secrets: aegis_gate::SecretPolicy::default(),
        scope: aegis_gate::ScopePolicy {
            allow_test_deletion: false,
            enforce: false,
            ..Default::default()
        },
        parts: vec![],
        sidecars: None,
        dependency_policy: Default::default(),
        test_mode: Default::default(),
    })
    .unwrap();
    let scope_step = report.step(StepName::Scope).unwrap();
    assert_eq!(scope_step.status, StepStatus::Passed);
    assert!(
        scope_step
            .detail
            .contains("deleted test file `tests/my_test.rs`"),
        "{:?}",
        scope_step.detail
    );
    assert!(!report.scope_warnings.is_empty());

    // 2. When enforce = true, fails the gate
    let report = aegis_gate::run_gate(&aegis_gate::GateRequest {
        tofu_state: None,
        repo: &dir,
        base: "main",
        profile: &rust,
        allowed: &allowed,
        repro: None,
        work_dir: &work.join("fail"),
        env: vec![],
        step_timeout: Duration::from_secs(10),
        cancel: CancelToken::new(),
        sandbox: None,
        fetch: None,
        build_cache: None,
        allowed_tests: vec![],
        reference_groups: vec![],
        sonar: None,
        audit: Default::default(),
        secrets: aegis_gate::SecretPolicy::default(),
        scope: aegis_gate::ScopePolicy {
            allow_test_deletion: false,
            enforce: true,
            ..Default::default()
        },
        parts: vec![],
        sidecars: None,
        dependency_policy: Default::default(),
        test_mode: Default::default(),
    })
    .unwrap();
    let scope_step = report.step(StepName::Scope).unwrap();
    assert_eq!(scope_step.status, StepStatus::Failed);
    assert!(
        scope_step
            .detail
            .contains("deleted test file `tests/my_test.rs`"),
        "{:?}",
        scope_step.detail
    );
}

#[test]
fn scope_enforcement_blocks_added_test_skips_when_configured() {
    let rust = profile(
        Language::Rust,
        "[gate]\nformat = false\nlint = false\nrepro_test = false\ntest = [\"true\"]\ncoverage = false\n",
    );
    let repo = Repo::new("rust", &[]);
    repo.write("tests/my_test.rs", "#[test]\nfn t() {}\n");
    repo.commit_base("add test to base");
    let dir = repo.dir();

    // Now edit to add #[ignore]
    repo.replace("tests/my_test.rs", "#[test]", "#[test]\n#[ignore]");

    let allowed = Default::default();
    let work = repo.work();

    let report = aegis_gate::run_gate(&aegis_gate::GateRequest {
        tofu_state: None,
        repo: &dir,
        base: "main",
        profile: &rust,
        allowed: &allowed,
        repro: None,
        work_dir: &work,
        env: vec![],
        step_timeout: Duration::from_secs(10),
        cancel: CancelToken::new(),
        sandbox: None,
        fetch: None,
        build_cache: None,
        allowed_tests: vec![],
        reference_groups: vec![],
        sonar: None,
        audit: Default::default(),
        secrets: aegis_gate::SecretPolicy::default(),
        scope: aegis_gate::ScopePolicy {
            allow_test_skips: false,
            enforce: true,
            ..Default::default()
        },
        parts: vec![],
        sidecars: None,
        dependency_policy: Default::default(),
        test_mode: Default::default(),
    })
    .unwrap();
    let scope_step = report.step(StepName::Scope).unwrap();
    assert_eq!(scope_step.status, StepStatus::Failed);
    assert!(
        scope_step
            .detail
            .contains("added test skip/ignore pattern `#[ignore`"),
        "{:?}",
        scope_step.detail
    );
}

#[test]
fn scope_enforcement_blocks_excessive_file_count() {
    let rust = profile(
        Language::Rust,
        "[gate]\nformat = false\nlint = false\nrepro_test = false\ntest = [\"true\"]\ncoverage = false\n",
    );
    let repo = Repo::new("rust", &[]);
    repo.write("src/extra1.rs", "pub fn e1() {}\n");
    repo.write("src/extra2.rs", "pub fn e2() {}\n");

    let allowed = Default::default();
    let dir = repo.dir();
    let work = repo.work();

    let report = aegis_gate::run_gate(&aegis_gate::GateRequest {
        tofu_state: None,
        repo: &dir,
        base: "main",
        profile: &rust,
        allowed: &allowed,
        repro: None,
        work_dir: &work,
        env: vec![],
        step_timeout: Duration::from_secs(10),
        cancel: CancelToken::new(),
        sandbox: None,
        fetch: None,
        build_cache: None,
        allowed_tests: vec![],
        reference_groups: vec![],
        sonar: None,
        audit: Default::default(),
        secrets: aegis_gate::SecretPolicy::default(),
        scope: aegis_gate::ScopePolicy {
            max_files: Some(1),
            enforce: true,
            ..Default::default()
        },
        parts: vec![],
        sidecars: None,
        dependency_policy: Default::default(),
        test_mode: Default::default(),
    })
    .unwrap();
    let scope_step = report.step(StepName::Scope).unwrap();
    assert_eq!(scope_step.status, StepStatus::Failed);
    assert!(
        scope_step.detail.contains("exceeded limit (1)"),
        "{:?}",
        scope_step.detail
    );
}

/// A crates.io package as `Cargo.lock` locks it.
fn left_pad(version: &str) -> String {
    format!(
        "\n[[package]]\nname = \"left-pad\"\nversion = \"{version}\"\n\
         source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
         checksum = \"{}\"\n",
        "0".repeat(64)
    )
}

/// The fixture with `left-pad` 1.0.0 locked on the base; its lockfile
/// without it.
fn with_locked_left_pad() -> (Repo, String) {
    let repo = Repo::new("rust", &[]);
    let lock = repo.read("Cargo.lock");
    repo.write("Cargo.lock", &format!("{lock}{}", left_pad("1.0.0")));
    repo.commit_base("lock left-pad");
    (repo, lock)
}

/// The audit passes: these tests are about the policy, not advisories.
fn rust_without_audit() -> aegis_lang::ResolvedProfile {
    profile(
        Language::Rust,
        &format!("audit = [\"true\", \"{{lockfile}}\"]\n{FAKE_COVERAGE}"),
    )
}

#[test]
fn a_bug_fix_keeps_every_locked_version() {
    // #500: version changes used to pass; only new packages were checked.
    let rust = rust_without_audit();
    let detail = |repo: &Repo| {
        let report = repo.gate(&rust, None);
        let deps = report.step(StepName::Dependencies).unwrap().clone();
        assert_eq!(deps.status, StepStatus::Failed, "{report}");
        deps.detail
    };
    let (repo, lock) = with_locked_left_pad();
    repo.write("Cargo.lock", &format!("{lock}{}", left_pad("1.0.1")));
    let bumped = detail(&repo);
    assert!(
        bumped.contains("Cargo.lock: `left-pad` 1.0.0 → 1.0.1")
            && bumped.contains("CVE job (#455)"),
        "{bumped}"
    );
    repo.write("Cargo.lock", &format!("{lock}{}", left_pad("0.9.0")));
    assert!(detail(&repo).contains("`left-pad` 1.0.0 → 0.9.0"));
    repo.write("Cargo.lock", &lock);
    assert!(detail(&repo).contains("`left-pad` 1.0.0 is removed"));
}

#[test]
fn a_cve_job_keeps_the_platform_s_upgrade_and_nothing_else() {
    use aegis_gate::{DependencyPolicy, Upgrade};
    let rust = rust_without_audit();
    let (repo, lock) = with_locked_left_pad();
    let upgraded = format!("{lock}{}", left_pad("1.0.1"));
    let policy = |version: &str| {
        DependencyPolicy::Upgrade(Upgrade {
            // As the registry compares names.
            package: "left_pad".into(),
            version: version.into(),
            files: [("Cargo.lock".to_owned(), upgraded.clone())].into(),
        })
    };
    // The gate's later steps run cargo, which rewrites a lockfile that
    // `Cargo.toml` does not back: each check writes its patch again.
    let deps = |lockfile: &str, version: &str| {
        repo.write("Cargo.lock", lockfile);
        let report = repo.gate_under(&rust, policy(version));
        report.step(StepName::Dependencies).unwrap().clone()
    };

    // The patch holds the platform's upgrade: allowed under its policy,
    // refused as a bug-fix.
    let ok = deps(&upgraded, "1.0.1");
    assert_ne!(ok.status, StepStatus::Failed, "{}", ok.detail);
    repo.write("Cargo.lock", &upgraded);
    assert_eq!(
        repo.gate(&rust, None)
            .step(StepName::Dependencies)
            .unwrap()
            .status,
        StepStatus::Failed
    );
    // The upgrade's file names another version than the job's.
    let wrong = deps(&upgraded, "1.0.3");
    assert!(
        wrong
            .detail
            .contains("no lockfile locks `left_pad` at 1.0.3"),
        "{}",
        wrong.detail
    );
    // The agent changed the lockfile again.
    let edited = deps(&format!("{lock}{}", left_pad("1.0.2")), "1.0.1");
    assert_eq!(edited.status, StepStatus::Failed);
    assert!(
        edited
            .detail
            .contains("Cargo.lock: differs from the platform's upgrade"),
        "{}",
        edited.detail
    );
    // The agent undid it: no lockfile change, and still a failure.
    let undone = deps(&format!("{lock}{}", left_pad("1.0.0")), "1.0.1");
    assert_eq!(undone.status, StepStatus::Failed, "{}", undone.detail);
    assert!(
        undone
            .detail
            .contains("differs from the platform's upgrade"),
        "{}",
        undone.detail
    );
    // A manifest beyond the upgrade.
    repo.replace(
        "Cargo.toml",
        "[dependencies]\n",
        "[dependencies]\nleft-pad = \"1\"\n",
    );
    let beyond = deps(&upgraded, "1.0.1");
    assert!(
        beyond
            .detail
            .contains("Cargo.toml: changed beyond the platform's upgrade"),
        "{}",
        beyond.detail
    );
}

/// #753 (ADR 0020): an upgrade job keeps what the platform's pre-pass
/// wrote, a protected toolchain file included, and nothing more; a
/// bug-fix still may not touch either.
#[test]
fn an_upgrade_job_keeps_the_pre_pass_and_nothing_else() {
    use aegis_gate::{DependencyPolicy, MajorUpgrade};
    let rust = rust_without_audit();
    let (repo, lock) = with_locked_left_pad();
    // The recipe also brings in a package from another source: it is the
    // approved recipe's, so the patch keeps it as a whole.
    let upgraded = format!(
        "{lock}{}\n[[package]]\nname = \"pad-core\"\nversion = \"2.0.0\"\n\
         source = \"git+https://example.com/pad-core?rev=abc#abc\"\n",
        left_pad("2.0.0")
    );
    let toolchain = "[toolchain]\nchannel = \"stable\"\n";
    let policy = DependencyPolicy::UpgradeMajor(MajorUpgrade {
        recipe: "left-pad-2".into(),
        version: "1".into(),
        files: [
            ("Cargo.lock".to_owned(), upgraded.clone()),
            ("rust-toolchain.toml".to_owned(), toolchain.to_owned()),
        ]
        .into(),
    });
    let deps = |policy: &DependencyPolicy| {
        repo.write("Cargo.lock", &upgraded);
        repo.write("rust-toolchain.toml", toolchain);
        let report = repo.gate_under(&rust, policy.clone());
        report.step(StepName::Dependencies).unwrap().clone()
    };

    // The pre-pass's own change passes under its policy...
    let ok = deps(&policy);
    assert_ne!(ok.status, StepStatus::Failed, "{}", ok.detail);
    // ...and a bug-fix job still may not make it.
    let locked = deps(&DependencyPolicy::Locked);
    assert_eq!(locked.status, StepStatus::Failed, "{}", locked.detail);
    assert!(
        locked.detail.contains("protected build configuration"),
        "{}",
        locked.detail
    );

    // The agent edits the manifest the pre-pass wrote.
    let edited = {
        let report = {
            repo.write("Cargo.lock", &format!("{lock}{}", left_pad("2.0.1")));
            repo.write("rust-toolchain.toml", toolchain);
            repo.gate_under(&rust, policy.clone())
        };
        report.step(StepName::Dependencies).unwrap().clone()
    };
    assert_eq!(edited.status, StepStatus::Failed, "{}", edited.detail);
    assert!(
        edited
            .detail
            .contains("Cargo.lock: differs from the platform's pre-pass (recipe `left-pad-2`)"),
        "{}",
        edited.detail
    );

    // A manifest beyond the pre-pass.
    repo.replace(
        "Cargo.toml",
        "[dependencies]\n",
        "[dependencies]\nleft-pad = \"2\"\n",
    );
    let beyond = deps(&policy);
    assert!(
        beyond
            .detail
            .contains("Cargo.toml: changed beyond the platform's pre-pass"),
        "{}",
        beyond.detail
    );
    repo.replace(
        "Cargo.toml",
        "[dependencies]\nleft-pad = \"2\"\n",
        "[dependencies]\n",
    );

    // A protected file the pre-pass did not write.
    repo.write(".cargo/config.toml", "[build]\nrustflags = []\n");
    let protected = deps(&policy);
    assert!(
        protected
            .detail
            .contains("protected build configuration: .cargo/config.toml"),
        "{}",
        protected.detail
    );
}

/// #509: a patch that adds a secret fails the `secrets` step, which names
/// the file, the line and the kind but never the value; the steps after it
/// do not run. A repo exception for a fixture lets it through.
#[test]
fn a_patch_adding_a_secret_fails_unless_the_repo_allows_it() {
    let rust = profile(
        Language::Rust,
        "[gate]\nformat = false\nlint = false\nrepro_test = false\ntest = [\"true\"]\ncoverage = false\n",
    );
    let repo = Repo::new("rust", &[]);
    // Built at run time, so no secret-shaped string sits in the source.
    let key = format!("AKIA{}", "QWERTYUIOP234567");
    repo.write(
        "tests/fixtures/creds.txt",
        &format!("aws_access_key_id = {key}\n"),
    );
    let dir = repo.dir();
    let allowed = Default::default();
    let work = repo.work();
    let gate = |sub: &str, secrets: aegis_gate::SecretPolicy| {
        aegis_gate::run_gate(&aegis_gate::GateRequest {
            tofu_state: None,
            repo: &dir,
            base: "main",
            profile: &rust,
            allowed: &allowed,
            repro: None,
            work_dir: &work.join(sub),
            env: vec![],
            step_timeout: Duration::from_secs(10),
            cancel: CancelToken::new(),
            sandbox: None,
            fetch: None,
            build_cache: None,
            allowed_tests: vec![],
            reference_groups: vec![],
            sonar: None,
            audit: Default::default(),
            scope: aegis_gate::ScopePolicy::default(),
            secrets,
            parts: vec![],
            sidecars: None,
            dependency_policy: Default::default(),
            test_mode: Default::default(),
        })
        .unwrap()
    };

    let report = gate("blocked", aegis_gate::SecretPolicy::default());
    let step = report.step(StepName::Secrets).unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{report}");
    assert!(
        step.detail
            .contains("tests/fixtures/creds.txt:1: aws-access-key"),
        "{}",
        step.detail
    );
    assert!(!step.detail.contains(&key), "the value is never shown");
    assert!(!report.to_string().contains(&key));
    assert_eq!(report.secrets_found, 1);
    assert_eq!(
        report.step(StepName::Test).unwrap().status,
        StepStatus::Skipped(Skip::NotRun)
    );
    assert!(!report.passed());

    let fixture = aegis_gate::SecretPolicy {
        allow: vec![aegis_gate::SecretException {
            path: "tests/fixtures/*".into(),
            kinds: vec!["aws-access-key".into()],
            reason: "a fake key the parser tests read".into(),
        }],
    };
    let report = gate("allowed", fixture);
    let step = report.step(StepName::Secrets).unwrap();
    assert_eq!(step.status, StepStatus::Passed, "{report}");
    assert!(step.detail.contains("1 let through"), "{}", step.detail);
    assert_eq!(report.secrets_found, 0);
}

/// A feature on the fixture (#676): the cart says how many items it holds.
const FEATURE: (&str, &str, &str) = (
    "src/lib.rs",
    "impl Cart {\n",
    "impl Cart {\n    pub fn count(&self) -> usize {\n        self.items.len()\n    }\n\n",
);

const ACCEPTANCE_TEST: &str = "use fixture_rust::cart;

#[test]
fn a_cart_counts_its_items() {
    assert_eq!(cart![1, 2].count(), 2);
}
";

fn acceptance(files: &[&str]) -> Repro {
    Repro {
        test: "a_cart_counts_its_items".into(),
        files: files.iter().map(|f| (*f).to_owned()).collect(),
    }
}

#[test]
fn a_feature_s_acceptance_tests_pass_without_failing_on_the_base() {
    use aegis_gate::DependencyPolicy;
    if !ready() {
        return;
    }
    let rust = profile(Language::Rust, FAKE_COVERAGE);
    let feature = || DependencyPolicy::AllowProposed(vec![]);
    let repo = Repo::new("rust", &[]);
    repo.replace(FEATURE.0, FEATURE.1, FEATURE.2);
    repo.write("tests/count.rs", ACCEPTANCE_TEST);

    // The test cannot fail on the base, which has no `count`: a bug-fix's
    // gate refuses it, a feature's takes it.
    let tests = acceptance(&["tests/count.rs"]);
    let report = repo.gate_feature(&rust, Some(&tests), feature());
    assert!(report.passed(), "{report}");
    assert_eq!(
        report.step(StepName::ReproTest).unwrap().status,
        StepStatus::Passed
    );
    let as_a_fix = repo.gate(&rust, Some(&tests));
    assert_eq!(
        as_a_fix.step(StepName::ReproTest).unwrap().status,
        StepStatus::Failed,
        "{as_a_fix}"
    );

    let refused = |repro: Option<&Repro>| {
        let report = repo.gate_feature(&rust, repro, feature());
        let step = report.step(StepName::ReproTest).unwrap().clone();
        assert_eq!(step.status, StepStatus::Failed, "{report}");
        step.detail
    };
    let none = refused(None);
    assert!(none.contains("must come with acceptance tests"), "{none}");
    let old = refused(Some(&acceptance(&["tests/count.rs", "Cargo.toml"])));
    assert!(
        old.contains("must be written by the patch") && old.contains("`Cargo.toml`"),
        "{old}"
    );
    let unnamed = refused(Some(&acceptance(&[])));
    assert!(unnamed.contains("name no file"), "{unnamed}");
    let wrong = Repro {
        test: "no_such_test".into(),
        files: vec!["tests/count.rs".into()],
    };
    let ran_nothing = refused(Some(&wrong));
    assert!(ran_nothing.contains("ran no test"), "{ran_nothing}");

    // Tests alone accept nothing.
    let only_tests = Repo::new("rust", &[]);
    only_tests.write(
        "tests/count.rs",
        &REPRO_TEST.replace("fourth_item_is_refused", "a_cart_counts_its_items"),
    );
    let report = only_tests.gate_feature(&rust, Some(&tests), feature());
    let step = report.step(StepName::ReproTest).unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{report}");
    assert!(
        step.detail.contains("implements nothing"),
        "{}",
        step.detail
    );
}

/// A crates.io package `name` as `Cargo.lock` locks it.
fn locked(name: &str, version: &str) -> String {
    left_pad(version).replace("\"left-pad\"", &format!("\"{name}\""))
}

#[test]
fn a_feature_adds_only_the_packages_its_plan_proposed() {
    use aegis_gate::{DependencyPolicy, ProposedDependency};
    let rust = rust_without_audit();
    let (repo, lock) = with_locked_left_pad();
    let proposed = |list: &[(&str, &str)]| {
        DependencyPolicy::AllowProposed(
            list.iter()
                .map(|(package, version)| ProposedDependency {
                    package: (*package).into(),
                    version: (*version).into(),
                })
                .collect(),
        )
    };
    // Cargo rewrites a lockfile `Cargo.toml` does not back: each check
    // writes the patch's again.
    let deps = |lockfile: &str, policy: DependencyPolicy| {
        repo.write("Cargo.lock", lockfile);
        let report = repo.gate_feature(&rust, None, policy);
        report.step(StepName::Dependencies).unwrap().clone()
    };
    let base = format!("{lock}{}", left_pad("1.0.0"));
    let added = format!("{base}{}", locked("right-pad", "2.0.0"));

    // Proposed and approved at that version, named as the registry does.
    let ok = deps(&added, proposed(&[("right_pad", "2.0.0")]));
    assert_ne!(ok.status, StepStatus::Failed, "{}", ok.detail);
    let other_version = deps(&added, proposed(&[("right-pad", "1.0.0")]));
    assert_eq!(other_version.status, StepStatus::Failed);
    assert!(
        other_version
            .detail
            .contains("`right-pad@2.0.0`: the approved plan proposed it at 1.0.0"),
        "{}",
        other_version.detail
    );
    let unproposed = deps(&added, proposed(&[]));
    assert!(
        unproposed
            .detail
            .contains("neither in the allow-list nor proposed"),
        "{}",
        unproposed.detail
    );
    // Proposing a package does not let a feature bump one already locked.
    let bumped = deps(
        &format!("{lock}{}", left_pad("1.0.1")),
        proposed(&[("left-pad", "1.0.1")]),
    );
    assert_eq!(bumped.status, StepStatus::Failed);
    assert!(
        bumped
            .detail
            .contains("`left-pad` 1.0.0 → 1.0.1: a feature keeps the locked versions"),
        "{}",
        bumped.detail
    );
}

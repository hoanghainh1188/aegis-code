//! #235 for Go: `go test -run` exits 0 when the id selects no test, so the
//! gate tells that apart from a test that passes (Go needed).

use crate::common;

use aegis_gate::{Repro, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile, tools_available};

const BUG: (&str, &str, &str) = (
    "cart.go",
    "len(c.items) >= MaxItems",
    "len(c.items) > MaxItems",
);

const REPRO_TEST: &str = "package cart

import (
	\"errors\"
	\"testing\"
)

func TestFourthItemIsRefused(t *testing.T) {
	if _, err := Of(1, 2, 3, 4); !errors.Is(err, ErrFull) {
		t.Fatalf(\"got %v, want ErrFull\", err)
	}
}
";

fn fixed() -> Option<Repo> {
    if !tools_available(&[&["go", "version"]]) {
        return None;
    }
    let repo = Repo::new("go", &[BUG]);
    repo.replace(BUG.0, BUG.2, BUG.1);
    repo.write("issue_regression_test.go", REPRO_TEST);
    Some(repo)
}

fn repro(test: &str) -> Repro {
    Repro {
        test: test.into(),
        files: vec!["issue_regression_test.go".into()],
    }
}

#[test]
fn an_id_that_selects_no_test_is_refused_as_such() {
    let Some(repo) = fixed() else { return };
    let id = "issue_regression_test.go::TestFourthItemIsRefused";
    let report = repo.gate(&profile(Language::Go, ""), Some(&repro(id)));
    let step = report.step(StepName::ReproTest).unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{report}");
    assert!(
        step.detail
            .contains(&format!("`{id}` ran no test with the patch")),
        "{}",
        step.detail
    );
}

#[test]
fn the_bare_test_name_runs_and_reproduces_the_issue() {
    let Some(repo) = fixed() else { return };
    let report = repo.gate(
        &profile(Language::Go, ""),
        Some(&repro("TestFourthItemIsRefused")),
    );
    let step = report.step(StepName::ReproTest).unwrap();
    assert_eq!(step.status, StepStatus::Passed, "{report}");
}

/// The base of #768: `Add` does not compile, so `go test ./...` builds no
/// package and runs no test.
const BROKEN: (&str, &str, &str) = (
    "cart.go",
    "len(c.items) >= MaxItems",
    "len(c.items) >= MaxItem",
);

fn unbuilt_base() -> Option<Repo> {
    if !tools_available(&[&["go", "version"]]) {
        return None;
    }
    Some(Repo::new("go", &[BROKEN]))
}

/// #768: both runs fail with `[build failed]`, which used to read as the
/// same failing test on both sides, so a patch that leaves the build
/// broken passed the test step.
#[test]
fn a_patch_that_leaves_the_package_unbuilt_fails_the_test_step() {
    let Some(repo) = unbuilt_base() else { return };
    repo.replace(
        "cart.go",
        "// MaxItems is the most",
        "// MaxItems is at most the most",
    );
    let report = repo.gate(&profile(Language::Go, ""), None);
    let step = report.step(StepName::Test).unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{report}");
    assert!(
        step.detail.contains("no test runs on the base revision"),
        "{}",
        step.detail
    );
}

#[test]
fn a_fix_that_makes_the_package_build_passes() {
    let Some(repo) = unbuilt_base() else { return };
    repo.replace(BROKEN.0, BROKEN.2, BROKEN.1);
    let report = repo.gate(&profile(Language::Go, ""), None);
    let step = report.step(StepName::Test).unwrap();
    assert_eq!(step.status, StepStatus::Passed, "{report}");
}

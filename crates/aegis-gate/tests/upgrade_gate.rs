//! The gate of an upgrade job (#755, ADR 0020 follow-up (d)). The base is
//! the tree as the platform's pre-pass left it: here a package that lost
//! the name its tests import, as an upgraded library renames an API, so
//! pytest stops at collection and no test runs there. That failure stands
//! for the reproduction; in exchange the whole test command must pass with
//! the patch, and the patch may change the base's tests only to follow the
//! upgrade.
#![cfg(unix)]

use crate::common;

use aegis_gate::{GateReport, Repro, Skip, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile, tools_available};

const PYTEST: &str = r#"
[gate]
format = false
lint = ["true"]
test = ["python", "-m", "pytest", "-p", "no:cacheprovider"]
test_output = "pytest"
repro_test = ["python", "-m", "pytest", "-p", "no:cacheprovider", "{test}"]
coverage = false
"#;

const TESTS: &str = "tests/test_cart.py";

fn ready() -> bool {
    tools_available(&[&["python", "-m", "pytest", "--version"]])
}

/// The upgraded tree: `CartFullError` is `CartFull` now.
fn upgraded() -> Repo {
    Repo::new(
        "python",
        &[("cart/__init__.py", "class CartFullError", "class CartFull")],
    )
}

/// The patch: the package's own code and the base's tests, following the
/// rename.
fn follow_the_rename(repo: &Repo) {
    repo.replace("cart/__init__.py", "raise CartFullError", "raise CartFull");
    let tests = repo.read(TESTS).replace("CartFullError", "CartFull");
    repo.write(TESTS, &tests);
}

fn step(report: &GateReport, name: StepName) -> (StepStatus, String) {
    let s = report
        .steps
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no {name:?} step: {report:#?}"));
    (s.status.clone(), s.detail.clone())
}

#[test]
fn tests_that_follow_the_upgrade_pass_without_a_reproduction_test() {
    if !ready() {
        return;
    }
    let repo = upgraded();
    follow_the_rename(&repo);
    let report = repo.gate_upgrade(&profile(Language::Python, PYTEST), None);
    assert!(report.passed(), "{report:#?}");
    let (status, _) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Skipped(Skip::ByUpgrade));
}

#[test]
fn a_patch_that_deletes_the_failing_test_is_refused() {
    if !ready() {
        return;
    }
    let repo = upgraded();
    let kept = repo.read(TESTS);
    let without = kept
        .split("\n\n\ndef test_refuses_a_fourth_item")
        .next()
        .unwrap()
        .replace("CartFullError, ", "");
    repo.write(TESTS, &format!("{without}\n"));
    let report = repo.gate_upgrade(&profile(Language::Python, PYTEST), None);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(detail.contains("weakens tests the base has"), "{detail}");
    assert!(
        detail.contains("`tests/test_cart.py`: 1 tests, 2 before, 1 assertions, 2 before"),
        "{detail}"
    );
}

#[test]
fn a_deleted_test_file_or_an_added_skip_is_refused() {
    if !ready() {
        return;
    }
    let deleted = upgraded();
    std::fs::remove_file(deleted.dir().join(TESTS)).unwrap();
    let report = deleted.gate_upgrade(&profile(Language::Python, PYTEST), None);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(detail.contains("`tests/test_cart.py`: deleted"), "{detail}");

    let skipped = upgraded();
    follow_the_rename(&skipped);
    skipped.replace(
        TESTS,
        "def test_refuses",
        "@pytest.mark.skip\ndef test_refuses",
    );
    let report = skipped.gate_upgrade(&profile(Language::Python, PYTEST), None);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(detail.contains("1 skip markers, 0 before"), "{detail}");
}

#[test]
fn a_test_file_moved_under_its_name_is_kept() {
    if !ready() {
        return;
    }
    let repo = upgraded();
    follow_the_rename(&repo);
    let tests = repo.read(TESTS);
    std::fs::remove_file(repo.dir().join(TESTS)).unwrap();
    repo.write("tests/unit/test_cart.py", &tests);
    let report = repo.gate_upgrade(&profile(Language::Python, PYTEST), None);
    assert!(report.passed(), "{report:#?}");
}

#[test]
fn every_test_must_pass_with_no_base_to_compare_with() {
    if !ready() {
        return;
    }
    let repo = upgraded();
    follow_the_rename(&repo);
    repo.replace("cart/__init__.py", "sum(self.items)", "sum(self.items) + 1");
    let report = repo.gate_upgrade(&profile(Language::Python, PYTEST), None);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("the whole test command must pass"),
        "{detail}"
    );
    assert!(detail.contains("test_adds_up_prices"), "{detail}");
}

#[test]
fn a_regression_test_runs_with_the_patch_only() {
    if !ready() {
        return;
    }
    let regression = |body: &str| {
        let repo = upgraded();
        follow_the_rename(&repo);
        repo.write(
            "tests/test_upgrade.py",
            &format!("from cart import cart_of\n\n\ndef test_empty_cart():\n    {body}\n"),
        );
        let repro = Repro {
            test: "tests/test_upgrade.py::test_empty_cart".into(),
            files: vec!["tests/test_upgrade.py".into()],
        };
        let report = repo.gate_upgrade(&profile(Language::Python, PYTEST), Some(&repro));
        step(&report, StepName::ReproTest)
    };
    let (status, detail) = regression("assert cart_of().total == 0");
    assert_eq!(status, StepStatus::Passed, "{detail}");
    let (status, detail) = regression("assert cart_of().total == 1");
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(detail.contains("does not pass with the patch"), "{detail}");
}

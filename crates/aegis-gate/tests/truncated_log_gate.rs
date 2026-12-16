//! A test command whose output goes over what the gate keeps of it
//! (#868): the middle of the log is dropped, so failing tests may be
//! missing from it, and the patch's failures cannot be compared with the
//! base's. The test step fails and says why, rather than passing "as on
//! the base revision".
#![cfg(unix)]

use crate::common;

use aegis_gate::{StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile};

/// pytest's summary after more output than the gate keeps; the same on
/// the base and with the patch.
const NOISY_TESTS: &str = r#"#!/bin/sh
echo "============================= test session starts =============================="
head -c 34000000 /dev/zero | tr '\0' 'x'
echo
echo "=========================== short test summary info ============================"
echo "FAILED tests/test_cart.py::test_old - assert 1 == 2"
echo "========================= 1 failed, 3 passed in 0.12s =========================="
exit 1
"#;

const PROFILE: &str = r#"
[gate]
format = false
lint = ["true"]
test = ["sh", "ci/test.sh"]
test_output = "pytest"
coverage = false
"#;

#[test]
fn a_test_log_over_the_cap_fails_the_test_step() {
    let repo = Repo::new("python", &[]);
    repo.write("ci/test.sh", NOISY_TESTS);
    repo.commit_base("noisy tests");
    repo.write("README.md", "tidied\n");
    let report = repo.gate(&profile(Language::Python, PROFILE), None);
    let step = report
        .steps
        .iter()
        .find(|s| s.name == StepName::Test)
        .unwrap_or_else(|| panic!("no test step: {report:#?}"));
    assert_eq!(step.status, StepStatus::Failed, "{}", step.detail);
    assert!(
        step.detail.contains("went over what the gate keeps"),
        "{}",
        step.detail
    );
}

//! A reproduction step by Checkov check id (#746, ADR 0021): the repro's
//! `{test}` is a policy check that runs on the whole repo, so no file is
//! copied onto the base, and the gate reads the failing checks from
//! Checkov's JSON, not the exit code.
//!
//! `ci/policy.sh` is a shell stand-in for `checkov -o json` with two checks,
//! so CI needs no Checkov; its output has the shape Checkov 3.4 prints. The
//! last test runs the real Checkov on the `iac-tofu` fixture when it is on
//! the PATH.
#![cfg(unix)]

use crate::common;

use aegis_gate::{GateReport, Repro, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile, tools_available};

/// `CKV_AWS_24` fails while `network.tf` opens SSH to the world,
/// `CKV_AWS_79` while `compute.tf` allows IMDSv1. With an id, only that
/// check runs; an id it does not know runs nothing. A `checkov:skip` is
/// refused before Checkov runs, as the IaC repos' script does.
const FAKE_CHECKOV: &str = r#"#!/bin/sh
if grep -rn 'checkov:skip' --include='*.tf' .; then
  echo "inline checkov:skip is not allowed"; exit 1
fi
case "${1:-all}" in
  all|CKV_AWS_24|CKV_AWS_79) ;;
  *) printf '{\n "passed": 0,\n "failed": 0,\n "skipped": 0,\n "parsing_errors": 0,\n "resource_count": 0,\n "checkov_version": "3.4.3"\n}\n'; exit 0 ;;
esac
passed=0; failed=0; found=""
check() { # id resource failing
  if [ "${1#$want}" != "$1" ] || [ "$want" = all ]; then :; else return; fi
  if [ "$3" = yes ]; then
    failed=$((failed + 1))
    found="$found${found:+,}{\"check_id\": \"$1\", \"resource\": \"$2\", \"file_path\": \"/x.tf\"}"
  else
    passed=$((passed + 1))
  fi
}
want="${1:-all}"
grep -q 'ssh_cidr = "0.0.0.0/0"' network.tf && ssh=yes || ssh=no
grep -q 'http_tokens = "optional"' compute.tf && imds=yes || imds=no
check CKV_AWS_24 aws_security_group.web "$ssh"
check CKV_AWS_79 aws_instance.web "$imds"
printf '{\n "check_type": "terraform",\n "results": {"failed_checks": [%s]},\n "summary": {"passed": %d, "failed": %d, "skipped": 0, "parsing_errors": 0, "resource_count": 2, "checkov_version": "3.4.3"}\n}\n' "$found" "$passed" "$failed"
[ "$failed" = 0 ]
"#;

const POLICY: &str = r#"
[gate]
format = false
lint = false
typecheck = false
coverage = false
test = ["sh", "ci/policy.sh"]
test_output = "checkov_json"
repro_test = ["sh", "ci/policy.sh", "{test}"]
"#;

const SSH_OPEN: &str = "ssh_cidr = \"0.0.0.0/0\"\n";
const SSH_OFFICE: &str = "ssh_cidr = \"203.0.113.0/24\"\n";
const IMDS_V2: &str = "http_tokens = \"required\"\n";

/// A stack with SSH open to the world on the base.
fn stack() -> Repo {
    let repo = Repo::new("python", &[]);
    repo.write("ci/policy.sh", FAKE_CHECKOV);
    repo.write("network.tf", SSH_OPEN);
    repo.write("compute.tf", IMDS_V2);
    repo.commit_base("a stack");
    repo
}

fn repro(check: &str, files: &[&str]) -> Repro {
    Repro {
        test: check.into(),
        files: files.iter().map(|f| (*f).to_owned()).collect(),
    }
}

fn step(report: &GateReport, name: StepName) -> (StepStatus, String) {
    let s = report
        .steps
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no {name:?} step: {report:#?}"));
    (s.status.clone(), s.detail.clone())
}

fn gate(repo: &Repo, repro: &Repro) -> GateReport {
    repo.gate(&profile(Language::Python, POLICY), Some(repro))
}

#[test]
fn a_fix_passes_with_the_file_it_changed_listed() {
    // In the live run the agent listed the `.tf` file it fixed; the gate
    // copied it onto the base, where the check then passed too (#746).
    let repo = stack();
    repo.write("network.tf", SSH_OFFICE);
    for files in [&["network.tf"][..], &[]] {
        let report = gate(&repo, &repro("CKV_AWS_24", files));
        let (status, detail) = step(&report, StepName::ReproTest);
        assert_eq!(status, StepStatus::Passed, "files {files:?}: {detail}");
        let (status, detail) = step(&report, StepName::Test);
        assert_eq!(status, StepStatus::Passed, "{detail}");
    }
    assert_eq!(repo.read("network.tf"), SSH_OFFICE);
}

#[test]
fn a_check_that_passes_on_the_base_is_refused() {
    let repo = stack();
    repo.write("network.tf", SSH_OFFICE);
    let report = gate(&repo, &repro("CKV_AWS_79", &["compute.tf"]));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Failed);
    assert!(detail.contains("passes on the base"), "{detail}");
    assert!(!detail.contains("copied"), "{detail}");
}

#[test]
fn a_check_the_patch_leaves_failing_is_refused() {
    let repo = stack();
    repo.write("compute.tf", "http_tokens = \"required\" # unrelated\n");
    let report = gate(&repo, &repro("CKV_AWS_24", &[]));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Failed);
    assert!(detail.contains("does not pass with the patch"), "{detail}");
}

#[test]
fn an_unknown_check_id_runs_nothing() {
    let repo = stack();
    repo.write("network.tf", SSH_OFFICE);
    let report = gate(&repo, &repro("CKV_AWS_2", &[]));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Failed);
    assert!(detail.contains("ran no test"), "{detail}");
}

#[test]
fn a_silenced_finding_is_not_a_pass() {
    let repo = stack();
    repo.write(
        "network.tf",
        &format!("# checkov:skip=CKV_AWS_24\n{SSH_OPEN}"),
    );
    let report = gate(&repo, &repro("CKV_AWS_24", &[]));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Failed);
    assert!(detail.contains("does not pass with the patch"), "{detail}");
}

#[test]
fn another_check_that_newly_fails_fails_the_test_step() {
    let repo = stack();
    repo.write("network.tf", SSH_OFFICE);
    repo.write("compute.tf", "http_tokens = \"optional\"\n");
    let report = gate(&repo, &repro("CKV_AWS_24", &["network.tf"]));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Passed, "{detail}");
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed);
    assert!(detail.contains("CKV_AWS_79"), "{detail}");
}

/// The IaC repos' own `ci/policy.sh` with Checkov itself, as in the live
/// run (#735): SSH opened to the world on the base, the office CIDR put
/// back by the patch, the `.tf` file listed as the agent listed it.
#[test]
fn the_iac_stack_s_finding_reproduces_with_checkov() {
    if !tools_available(&[&["checkov", "--version"]]) {
        return;
    }
    const OFFICE: &str = "cidr_blocks = [var.admin_cidr]";
    const WORLD: &str = "cidr_blocks = [\"0.0.0.0/0\"]\n  }\n\n  egress";
    let repo = Repo::new(
        "iac-tofu",
        &[("network.tf", OFFICE, "cidr_blocks = [\"0.0.0.0/0\"]")],
    );
    repo.replace(
        "network.tf",
        WORLD,
        &WORLD.replace("[\"0.0.0.0/0\"]", "[var.admin_cidr]"),
    );
    assert!(repo.read("network.tf").contains(OFFICE));
    let report = gate(&repo, &repro("CKV_AWS_24", &["network.tf"]));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Passed, "{detail}");
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Passed, "{detail}");
}

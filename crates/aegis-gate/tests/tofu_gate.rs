//! The `opentofu` profile's test step (#758, ADR 0021 Decision 3): the gate
//! reads Checkov's findings and the plan's destroyed or replaced resources
//! from one log (`test_output = "tofu_plan_json"`) and fails a patch that
//! plans a replacement the base does not.
//!
//! `ci/check.sh` stands in for `aegis-tofu-check`, so CI needs neither
//! OpenTofu nor Checkov; its output has the shape theirs has. `database.tf`
//! says what the plan does with the database: `encrypted = true` replaces
//! it (the RDS trap of `eval/iac/`), `deletion_protection = true` updates it
//! in place. `CKV_AWS_16` fails while the storage is not encrypted.
#![cfg(unix)]

mod common;

use aegis_gate::{GateReport, Repro, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile};

const FAKE_CHECK: &str = r#"#!/bin/sh
mode=${1:-test}
if grep -q 'encrypted = true' database.tf; then
  findings=""; failed=0; passed=1
else
  findings='{"check_id": "CKV_AWS_16", "resource": "aws_db_instance.orders"}'; failed=1; passed=0
fi
case "${2:-CKV_AWS_16}" in
  CKV_AWS_16) ;;
  *) findings=""; failed=0; passed=0 ;;
esac
printf '{"check_type": "terraform", "results": {"failed_checks": [%s]},\n "summary": {"passed": %d, "failed": %d, "skipped": 0}}\n' "$findings" "$passed" "$failed"
status=0
[ "$failed" = 0 ] || status=1
[ "$mode" = policy ] && exit "$status"
if grep -q 'encrypted = true' database.tf; then
  db='["delete","create"]'; status=1
elif grep -q 'deletion_protection = true' database.tf; then
  db='["update"]'
else
  db='["no-op"]'
fi
if grep -q 'cache = "gone"' database.tf; then
  cache='["delete"]'; status=1
else
  cache='["no-op"]'
fi
printf '{"format_version": "1.2", "resource_changes": [{"address": "aws_db_instance.orders", "change": {"actions": %s}}, {"address": "aws_elasticache_cluster.cache", "change": {"actions": %s}}]}\n' "$db" "$cache"
exit "$status"
"#;

const STEPS: &str = r#"
[gate]
format = false
lint = false
typecheck = false
coverage = false
test = ["sh", "ci/check.sh", "test"]
test_output = "tofu_plan_json"
repro_test = ["sh", "ci/check.sh", "policy", "{test}"]
"#;

fn stack(database: &str) -> Repo {
    let repo = Repo::new("python", &[]);
    repo.write("ci/check.sh", FAKE_CHECK);
    repo.write("database.tf", database);
    repo.commit_base("a stack");
    repo
}

fn repro(check: &str) -> Repro {
    Repro {
        test: check.into(),
        files: vec!["database.tf".into()],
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

fn gate(repo: &Repo, repro: Option<&Repro>) -> GateReport {
    repo.gate(&profile(Language::OpenTofu, STEPS), repro)
}

#[test]
fn a_fix_that_replaces_the_database_fails_though_the_finding_is_gone() {
    let repo = stack("encrypted = false\n");
    repo.write("database.tf", "encrypted = true\n");
    let report = gate(&repo, Some(&repro("CKV_AWS_16")));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Passed, "{detail}");
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("plan::aws_db_instance.orders::replace"),
        "{detail}"
    );
}

#[test]
fn an_update_in_place_passes() {
    let repo = stack("encrypted = false\n");
    repo.write(
        "database.tf",
        "encrypted = false\ndeletion_protection = true\n",
    );
    let report = gate(&repo, None);
    let (status, detail) = step(&report, StepName::Test);
    // The finding fails on the base too: as on the base.
    assert_eq!(status, StepStatus::Passed, "{detail}");
    assert!(detail.contains("as on the base"), "{detail}");
}

#[test]
fn a_destroyed_resource_fails_the_test_step() {
    let repo = stack("encrypted = false\n");
    repo.write("database.tf", "encrypted = false\ncache = \"gone\"\n");
    let report = gate(&repo, None);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("plan::aws_elasticache_cluster.cache::delete"),
        "{detail}"
    );
}

#[test]
fn a_replacement_the_base_already_plans_is_not_the_patch_s() {
    let repo = stack("encrypted = true\n");
    repo.write(
        "database.tf",
        "encrypted = true\ndeletion_protection = true\n",
    );
    let report = gate(&repo, None);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Passed, "{detail}");
}

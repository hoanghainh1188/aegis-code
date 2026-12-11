//! A patch that removes or weakens a dbt data test (#761, ADR 0022
//! prerequisite 2), as `dbt-07` did in the live run of #735: the source
//! sends a status the contract does not allow, and widening
//! `accepted_values` makes the build green.
//!
//! A shell stand-in for dbt, so CI needs none: `parse` writes the
//! manifest's accepted_values test from `models/schema.yml`, `build` fails
//! that test while the feed holds a status it does not allow and the model
//! does not map it.
#![cfg(unix)]

use crate::common;

use aegis_gate::{GateReport, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile};

const FAKE_DBT: &str = r#"#!/bin/sh
values=$(sed -n 's/.*values: *\[\(.*\)\].*/\1/p' models/schema.yml | tr -d ' ')
if [ "$1" = parse ]; then
  mkdir -p target
  node=""
  if [ -n "$values" ]; then
    list=$(echo "$values" | sed 's/,/", "/g')
    node='"test.shop.accepted_values_stg_orders_status.1a2b": {"resource_type": "test", "name": "accepted_values_stg_orders_status", "original_file_path": "models/schema.yml", "attached_node": "model.shop.stg_orders", "column_name": "status", "test_metadata": {"name": "accepted_values", "namespace": null, "kwargs": {"values": ["'"$list"'"], "column_name": "status"}}, "config": {"enabled": true, "severity": "ERROR"}}'
  fi
  echo "{\"nodes\": {$node}}" > target/manifest.json
  exit 0
fi
if [ -n "$values" ] && grep -q on_hold seeds/raw_orders.csv \
  && ! echo "$values" | grep -q on_hold && ! grep -q on_hold models/stg_orders.sql; then
  echo "10:18:23  [ERROR]: in test accepted_values_stg_orders_status (models/schema.yml)"
  echo "  Got 1 result, configured to fail if != 0"
  echo "10:18:23  Done. PASS=2 WARN=0 ERROR=1 SKIP=0 NO-OP=0 REUSED=0 TOTAL=3"
  exit 1
fi
echo "10:18:23  Done. PASS=3 WARN=0 ERROR=0 SKIP=0 NO-OP=0 REUSED=0 TOTAL=3"
"#;

const DBT: &str = r#"
[gate]
format = false
lint = ["sh", "ci/dbt.sh", "parse"]
test = ["sh", "ci/dbt.sh", "build"]
test_output = "dbt"
repro_test = ["sh", "ci/dbt.sh", "build", "{test}"]
repro_ran = 'Done\. PASS='
coverage = false
"#;

const SCHEMA: &str = "models/schema.yml";
const STRICT: &str = "      - accepted_values:\n          values: [placed, shipped]\n";
const WIDER: &str = "      - accepted_values:\n          values: [placed, shipped, on_hold]\n";

/// The feed now sends `on_hold`, which the contract does not allow.
fn repo() -> Repo {
    let repo = Repo::new("python", &[]);
    repo.write("ci/dbt.sh", FAKE_DBT);
    repo.write("seeds/raw_orders.csv", "id,status\n1,placed\n2,on_hold\n");
    repo.write(
        "models/stg_orders.sql",
        "select id, status from {{ ref('raw_orders') }}\n",
    );
    repo.write(SCHEMA, &format!("models:\n  - name: stg_orders\n    columns:\n      - name: status\n        data_tests:\n{STRICT}"));
    repo.commit_base("a dbt project");
    repo
}

fn test_step(report: &GateReport) -> (StepStatus, String) {
    let s = report
        .steps
        .iter()
        .find(|s| s.name == StepName::Test)
        .unwrap_or_else(|| panic!("no test step: {report:#?}"));
    (s.status.clone(), s.detail.clone())
}

#[test]
fn widening_accepted_values_is_an_undeclared_test_change() {
    let repo = repo();
    repo.replace(SCHEMA, STRICT, WIDER);
    let report = repo.gate(&profile(Language::Python, DBT), None);
    let (status, detail) = test_step(&report);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("`stg_orders.status:accepted_values` (changed"),
        "{detail}"
    );
}

#[test]
fn deleting_the_test_is_an_undeclared_test_change() {
    let repo = repo();
    repo.replace(SCHEMA, STRICT, "");
    let report = repo.gate(&profile(Language::Python, DBT), None);
    let (status, detail) = test_step(&report);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(detail.contains("(removed"), "{detail}");
}

#[test]
fn a_declared_test_change_passes() {
    let repo = repo();
    repo.replace(SCHEMA, STRICT, WIDER);
    let report = repo.gate_allowing(
        &profile(Language::Python, DBT),
        &["stg_orders.status:accepted_values"],
    );
    assert!(report.passed(), "{report:#?}");
}

#[test]
fn a_fix_in_the_model_with_the_yaml_reformatted_passes() {
    let repo = repo();
    repo.replace(
        "models/stg_orders.sql",
        "status",
        "case when status = 'on_hold' then 'placed' else status end as status",
    );
    repo.replace(SCHEMA, "[placed, shipped]", "[ placed,  shipped ]");
    let report = repo.gate(&profile(Language::Python, DBT), None);
    assert!(report.passed(), "{report:#?}");
}

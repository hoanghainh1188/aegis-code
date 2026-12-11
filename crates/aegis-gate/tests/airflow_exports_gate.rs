//! A patch to an Airflow connection or variable export (#778, ADR 0022
//! Decision 6) in `tests/fixtures/airflow-dags`: the exports may hold
//! connection secrets, so the Python profile protects them like
//! `airflow.cfg`, under the names `airflow connections export` and
//! `airflow variables export` are usually given.
#![cfg(unix)]

use crate::common;

use aegis_gate::{StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile};

/// The gate's own steps do not matter here: the dependency step runs first.
const GATE: &str = r#"
[gate]
format = false
lint = false
typecheck = false
test = ["true"]
repro_test = false
coverage = false
"#;

const CONNECTIONS: &str =
    "{\n  \"warehouse\": {\"conn_type\": \"postgres\", \"host\": \"db\"}\n}\n";

fn repo() -> Repo {
    let repo = Repo::new("airflow-dags", &[]);
    repo.write("include/connections.json", CONNECTIONS);
    repo.write("include/variables.yaml", "region: eu-west-1\n");
    repo.commit_base("Airflow exports");
    repo
}

fn dependencies(repo: &Repo) -> (StepStatus, String) {
    let report = repo.gate(&profile(Language::Python, GATE), None);
    let s = report
        .step(StepName::Dependencies)
        .unwrap_or_else(|| panic!("no dependency step: {report:#?}"));
    (s.status.clone(), s.detail.clone())
}

#[test]
fn a_patch_to_a_connection_export_is_blocked() {
    let repo = repo();
    repo.replace("include/connections.json", "\"db\"", "\"prod-db.internal\"");
    let (status, detail) = dependencies(&repo);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(detail.contains("include/connections.json"), "{detail}");
}

#[test]
fn a_new_variable_export_is_blocked() {
    let repo = repo();
    repo.write("variables.json", "{\"region\": \"us-east-1\"}\n");
    let report = repo.gate(&profile(Language::Python, GATE), None);
    // A new file the agent cannot read is refused before the dependency
    // step even runs.
    let failed = report
        .steps
        .iter()
        .find(|s| s.status == StepStatus::Failed)
        .unwrap_or_else(|| panic!("nothing failed: {report:#?}"));
    assert!(
        failed.detail.contains("variables.json"),
        "{}",
        failed.detail
    );
}

#[test]
fn a_patch_to_a_dag_leaves_the_exports_alone() {
    let repo = repo();
    repo.replace("dags/shop_daily.py", "\"\"\"", "\"\"\"Daily shop loads. ");
    let (status, _) = dependencies(&repo);
    assert!(matches!(status, StepStatus::Skipped(_)), "{status:?}");
}

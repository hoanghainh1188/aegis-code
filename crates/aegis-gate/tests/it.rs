//! All integration tests of this crate, one test binary (#812): one link
//! instead of one per file. Each file below is a module.

mod common;
#[path = "../../../tests/exec_script.rs"]
mod exec_script;
#[path = "../../../tests/fixture_copy.rs"]
mod fixture_copy;

mod airflow_exports_gate;
mod checkov_gate;
mod data_pipeline_eval;
mod dbt_packages_gate;
mod dbt_sandbox_eval;
mod dbt_test_changes_gate;
mod egress;
mod go_gate;
mod golden_master_sidecar_eval;
mod java_tree;
mod parts_gate;
mod polyglot_gate;
mod python_gate;
mod rerun_gate;
mod rust_gate;
mod sandbox_gate;
mod sandbox_profiles;
mod sidecar_gate;
mod tmpdir_gate;
mod tofu_gate;
mod truncated_log_gate;
mod unbuilt_base_gate;
mod upgrade_gate;

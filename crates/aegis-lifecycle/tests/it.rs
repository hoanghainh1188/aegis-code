//! All integration tests of this crate, one test binary (#812): one link
//! instead of one per file. Each file below is a module.

mod common;
#[path = "../../../tests/exec_script.rs"]
mod exec_script;

mod ci_run;
mod cve;
mod data_contract;
mod dbt_sidecar;
mod deprecation_batch;
mod execution_pool;
mod feature_restack;
mod lifecycle;
mod memory_eval;
mod memory_sources;
mod monorepo;
mod open_issues;
mod presets;
mod remote_execution;
mod sonar_batch;
mod upgrade_job;

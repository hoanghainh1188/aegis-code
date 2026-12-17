//! Gate runner (design §6.1): the steps of the repo's language profile in
//! order (ADR 0004), stopping at the first failure, with a structured
//! report and a short text for the agent.
//!
//! This first version runs on the machine with a clean environment (#11);
//! the same steps move into the sandbox container with #5. Sonar runs when
//! the request has a server for it (#91), and is reported as not
//! configured otherwise.

mod build_cache;
mod command;
mod data_contract;
mod dbt_manifest;
mod dbt_profile;
mod dependency_policy;
mod deps;
mod docker;
mod egress;
mod error;
#[cfg(test)]
#[path = "../../../tests/exec_script.rs"]
mod exec_script;
mod failures;
mod findings;
mod gate;
mod git;
mod golden_master;
mod integrity;
mod orphans;
mod parts;
mod report;
mod sandbox;
mod scope;
mod secret_scan;
pub mod secrets;
mod sidecar;
mod sonar;
mod spawn;
mod tofu_state;
pub mod untrusted;

pub use build_cache::{BuildCache, LAST_USED, REFRESHED, mark_refreshed, mark_used};
pub use command::{CancelToken, Exit, INHERITED_ENV, Ran, Runner, out_of_memory};
pub use data_contract::{
    DataContractFailure, MANIFEST_PATH, MAX_ROWS, Upstream, data_contract_failure, failing_rows,
    show_command,
};
pub use dbt_profile::DbtProfile;
pub use dependency_policy::{
    DependencyPolicy, MajorUpgrade, ProposedDependency, Upgrade, same_package,
};
pub use docker::{CREATED_LABEL, OWNER_LABEL};
pub use egress::{Egress, EgressSession};
pub use error::GateError;
pub use failures::{DID_NOT_FINISH, failing_tests, failing_tests_with};
pub use gate::{AuditPolicy, FetchStep, GateRequest, ReferenceGroup, Repro, TestMode, run_gate};
pub use git::changed_lines;
pub use orphans::{ORPHAN_AGE, Swept, sweep_orphans, sweep_orphans_on_first_use};
pub use parts::GatePart;
pub use report::{
    GateReport, SidecarReport, Skip, StepName, StepReport, StepStatus, UpdatedReferences, tail,
};
pub use sandbox::{
    CLIENT_ENV, DockerCliBackend, Hardening, Limits, Sandbox, SandboxBackend, WORKDIR,
    check_runtime,
};
pub use scope::{ScopePolicy, ScopeViolations, analyze_scope, is_test_file};
pub use secret_scan::{SecretException, SecretFinding, SecretPolicy, SecretScan, scan_patch};
pub use sidecar::{SIDECAR_PREFIX, SidecarSession, SidecarSpec, Sidecars, check_sidecars};
pub use sonar::{Flow, FlowLocation, SonarIssue, SonarStep, TextRange, open_issues};
pub use spawn::{SpawnRetry, retry_busy};

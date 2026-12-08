//! Language profiles for target repos (ADR 0004).
//!
//! Everything that depends on the language of the repo being maintained
//! (ACI grammar, edit checks, gate steps, dependencies, sandbox, Sonar,
//! prompt conventions) comes from a [`Profile`]. Defaults live in
//! `profiles/<language>.toml`; a repo overrides them with
//! [`ProfileOverrides`]. `aegis-aci`, `aegis-gate` and the issue lifecycle
//! read the resolved profile and name no tool of any language.

mod command;
mod dbt_lock;
mod deprecation;
mod deps;
mod eol;
mod error;
mod go_lock;
mod grammar;
mod language;
mod lockfile;
mod maven_lock;
mod maven_tree;
mod npm_lock;
mod nuget_lock;
mod parts;
mod php_lock;
mod pnpm_lock;
mod policy;
mod profile;
mod python_lock;
mod resolve;
mod symbols;
mod syntax;
mod test_path;
mod yarn_lock;

pub use command::{CommandTemplate, Placeholder};
pub use deprecation::{Deprecation, DeprecationOutput, Deprecations, read_deprecations};
pub use deps::{
    DependencyViolation, LockedDependency, VersionChange, ViolationKind, new_dependency_violations,
    version_changes,
};
pub use eol::{
    ComponentKind, DetectedComponent, EolCatalog, EolCycle, EolFinding, EolStatus, EolValue,
    YmdDate, check_eol, detect_components, detect_components_in_git, major_number,
};
pub use error::LangError;
pub use language::Language;
pub use lockfile::{AllowList, read_lockfile};
pub use parts::{ProfilePart, RepoProfiles, check_dir, deepest, in_dir, join_dir, part_label};
pub use policy::{check_advisory, check_license, default_licenses, deny_config, osv_config};
pub use profile::{
    ALWAYS_PROTECTED, Coverage, CoverageFormat, Dependencies, DependencyTree, Detect, FileMatch,
    GateSteps, LspOptions, Profile, ProfileBudget, Profiles, Sandbox, Sonar, SonarScanner,
    TestOutput, find_reports, glob_match, path_glob,
};
pub use resolve::{
    CustomHarness, DBT_FETCH_HOSTS, DbtTarget, GateOverrides, GatePlan, ProfileOverrides,
    ReferenceUpdate, ResolvedProfile, SkipReason, Step, StepOverride, TreeOverride,
};
pub use symbols::{Symbol, SymbolKind, has_symbol_query, symbols, symbols_in};
pub use syntax::{MAX_SOURCE_BYTES, SyntaxError, has_grammar, syntax_errors, syntax_errors_in};
pub use test_path::is_test_path;

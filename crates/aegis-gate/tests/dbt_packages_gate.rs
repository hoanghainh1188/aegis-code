//! A patch that changes a dbt project's packages (#777): `packages.yml` is
//! a manifest and `package-lock.yml` its lockfile, so the gate's dependency
//! check sees them as it sees `uv.lock`. A bug fix adds no package and
//! moves none.
//!
//! A shell stand-in for dbt, as in `dbt_test_changes_gate.rs`, so CI needs
//! none; the dependency step does not run it.
#![cfg(unix)]

use crate::common;

use aegis_gate::{StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile};

const FAKE_DBT: &str = r#"#!/bin/sh
if [ "$1" = parse ]; then
  mkdir -p target
  echo '{"nodes": {}}' > target/manifest.json
  exit 0
fi
echo "10:18:23  Done. PASS=1 WARN=0 ERROR=0 SKIP=0 NO-OP=0 REUSED=0 TOTAL=1"
"#;

const DBT: &str = r#"
[gate]
format = false
lint = ["sh", "ci/dbt.sh", "parse"]
test = ["sh", "ci/dbt.sh", "build"]
test_output = "dbt"
repro_test = false
coverage = false
"#;

const PACKAGES: &str = "packages:\n  - package: dbt-labs/dbt_utils\n    version: 1.3.0\n";
const LOCK: &str = "packages:\n  - name: dbt_utils\n    package: dbt-labs/dbt_utils\n    \
                    version: 1.3.0\nsha1_hash: 226ae69cdfbc9367e2aa2c472b01f99dbce11de0\n";

fn repo() -> Repo {
    let repo = Repo::new("python", &[]);
    repo.write("ci/dbt.sh", FAKE_DBT);
    repo.write("models/orders.sql", "select 1 as id\n");
    repo.write("packages.yml", PACKAGES);
    repo.write("package-lock.yml", LOCK);
    repo.commit_base("a dbt project with a package");
    repo
}

fn dependencies(repo: &Repo) -> (StepStatus, String) {
    let report = repo.gate(&profile(Language::Python, DBT), None);
    let s = report
        .step(StepName::Dependencies)
        .unwrap_or_else(|| panic!("no dependency step: {report:#?}"));
    (s.status.clone(), s.detail.clone())
}

#[test]
fn a_new_package_without_its_lock_is_blocked() {
    let repo = repo();
    repo.write(
        "packages.yml",
        &format!("{PACKAGES}  - package: dbt-labs/codegen\n    version: 0.13.1\n"),
    );
    let (status, detail) = dependencies(&repo);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("packages.yml changed but no lockfile did"),
        "{detail}"
    );
}

#[test]
fn a_new_locked_package_is_a_new_dependency() {
    let repo = repo();
    repo.write(
        "packages.yml",
        &format!("{PACKAGES}  - package: dbt-labs/codegen\n    version: 0.13.1\n"),
    );
    repo.write(
        "package-lock.yml",
        &LOCK.replace(
            "sha1_hash",
            "  - name: codegen\n    package: dbt-labs/codegen\n    version: 0.13.1\nsha1_hash",
        ),
    );
    let (status, detail) = dependencies(&repo);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("package-lock.yml") && detail.contains("dbt-labs/codegen"),
        "{detail}"
    );
}

#[test]
fn a_moved_package_is_a_locked_version_changed() {
    let repo = repo();
    repo.write("packages.yml", &PACKAGES.replace("1.3.0", "1.4.2"));
    repo.write("package-lock.yml", &LOCK.replace("1.3.0", "1.4.2"));
    let (status, detail) = dependencies(&repo);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(detail.contains("dbt-labs/dbt_utils"), "{detail}");
}

#[test]
fn a_patch_that_leaves_the_packages_alone_skips_the_check() {
    let repo = repo();
    repo.write("models/orders.sql", "select 2 as id\n");
    let (status, _) = dependencies(&repo);
    assert!(matches!(status, StepStatus::Skipped(_)), "{status:?}");
}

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

use crate::common;

use aegis_gate::{GateReport, Repro, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile, tools_available};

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

/// The check of a stack with a state (#745): it plans against the file
/// `AEGIS_TOFU_STATE` names, as `aegis-tofu-check` does, and says where it
/// found it. The plan it prints holds no value of the state.
const STATEFUL_CHECK: &str = r#"#!/bin/sh
state=${AEGIS_TOFU_STATE:-}
case $state in
  "") echo "no state"; exit 1 ;;
  "$PWD"/*) echo "the state is in the tree: $state"; exit 1 ;;
esac
grep -q '"serial": 7' "$state" || { echo "not the operator's state"; exit 1; }
if grep -q 'encrypted = true' database.tf; then db='["delete","create"]'; else db='["no-op"]'; fi
printf '{"format_version": "1.2", "resource_changes": [{"address": "aws_db_instance.orders", "change": {"actions": %s, "replace_paths": [["storage_encrypted"]]}}]}\n' "$db"
case $db in *delete*) exit 1 ;; esac
"#;

/// A state as `tofu state pull` gives it, with a password in it.
const STATE: &str = r#"{"version": 4, "serial": 7, "resources": [{"type": "aws_db_instance", "name": "orders",
"instances": [{"attributes": {"password": "hunter2-in-the-state", "storage_encrypted": false}}]}]}"#;

#[test]
fn the_plan_runs_against_a_state_outside_the_tree() {
    let repo = Repo::new("python", &[]);
    repo.write("ci/check.sh", STATEFUL_CHECK);
    repo.write("database.tf", "encrypted = false\n");
    repo.commit_base("a stack");
    let state = repo.outside("prod.tfstate", STATE);
    let steps = STEPS.replace(
        r#"["sh", "ci/check.sh", "test"]"#,
        r#"["sh", "ci/check.sh"]"#,
    );
    let prof = profile(Language::OpenTofu, &steps);

    repo.write(
        "database.tf",
        "encrypted = false\ndeletion_protection = true\n",
    );
    let report = repo.gate_with_state(&prof, None, &state);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Passed, "{detail}");

    repo.write("database.tf", "encrypted = true\n");
    let report = repo.gate_with_state(&prof, None, &state);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("plan::aws_db_instance.orders::replace"),
        "{detail}"
    );
    // Neither the report nor the logs the agent and the ledger read hold
    // a value of the state, and the tree holds no copy.
    assert!(!format!("{report:?}").contains("hunter2"), "{report:#?}");
    for log in walk(&repo.work()).filter(|p| p.extension().is_some_and(|e| e == "log")) {
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains("hunter2"), "{}: {text}", log.display());
    }
    assert!(walk(&repo.dir()).all(|p| !p.to_string_lossy().ends_with(".tfstate")));
    assert_eq!(
        std::fs::read_to_string(&state).unwrap(),
        STATE,
        "the source is never written"
    );
    assert!(
        walk(&repo.work()).all(|p| !p.to_string_lossy().ends_with(".tfstate")),
        "the gate's copy is removed once it is done"
    );
}

#[test]
fn a_state_in_the_tree_is_refused() {
    let repo = stack("encrypted = false\n");
    repo.write("ci/prod.tfstate", STATE);
    let err = std::panic::catch_unwind(|| {
        repo.gate_with_state(
            &profile(Language::OpenTofu, STEPS),
            None,
            &repo.dir().join("ci/prod.tfstate"),
        )
    });
    assert!(err.is_err(), "the gate must refuse a state in the repo");
}

/// A stack of one `terraform_data` resource, its replacement keyed on
/// `trigger`; `extra` is added as it is.
fn real_stack(trigger: &str, extra: &str) -> String {
    format!(
        "resource \"terraform_data\" \"db\" {{\n  input = \"hunter2-applied\"\n  \
         triggers_replace = [\"{trigger}\"]\n}}\n{extra}"
    )
}

/// A repo whose test step is `docker/opentofu/aegis-tofu-check` itself,
/// with OpenTofu, Checkov stood in for; its base is `real_stack("v1")` and
/// the state is what applying that base left, with a value the plan must
/// not print. `None` when OpenTofu or Python is missing.
fn real_repo() -> Option<(Repo, std::path::PathBuf, aegis_lang::ResolvedProfile)> {
    if !tools_available(&[&["tofu", "version"], &["python3", "--version"]]) {
        eprintln!("skipped: tofu or python3 not installed");
        return None;
    }
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docker/opentofu/aegis-tofu-check")
        .canonicalize()
        .unwrap();
    let repo = Repo::new("python", &[]);
    let applied = repo.outside("applied.tf", "");
    let apply_dir = applied.with_file_name("apply");
    std::fs::create_dir_all(&apply_dir).unwrap();
    std::fs::write(apply_dir.join("main.tf"), real_stack("v1", "")).unwrap();
    for args in [
        &["init", "-no-color"][..],
        &["apply", "-auto-approve", "-no-color"],
    ] {
        let out = std::process::Command::new("tofu")
            .args(args)
            .current_dir(&apply_dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let state_text = std::fs::read_to_string(apply_dir.join("terraform.tfstate")).unwrap();
    assert!(state_text.contains("hunter2-applied"));
    let state = repo.outside("prod.tfstate", &state_text);
    let bin = applied.with_file_name("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join("checkov"),
        "#!/bin/sh\necho '{\"check_type\":\"terraform\",\"results\":{\"failed_checks\":[]},\
         \"summary\":{\"passed\":1,\"failed\":0,\"skipped\":0}}'\n",
    )
    .unwrap();
    std::process::Command::new("chmod")
        .arg("+x")
        .arg(bin.join("checkov"))
        .status()
        .unwrap();
    repo.write(
        "ci/run.sh",
        &format!(
            "PATH={}:$PATH exec sh {} test\n",
            bin.display(),
            script.display()
        ),
    );
    repo.write("main.tf", &real_stack("v1", ""));
    repo.commit_base("a stack");
    let steps = STEPS.replace(r#"["sh", "ci/check.sh", "test"]"#, r#"["sh", "ci/run.sh"]"#);
    Some((repo, state, profile(Language::OpenTofu, &steps)))
}

/// No log of the gate holds a value of the state.
fn assert_no_value_in_logs(repo: &Repo, report: &GateReport) {
    assert!(!format!("{report:?}").contains("hunter2"), "{report:#?}");
    let logs: Vec<_> = walk(&repo.work())
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .collect();
    assert!(!logs.is_empty());
    for log in logs {
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains("hunter2"), "{}: {text}", log.display());
    }
}

/// `tofu show -json` holds the whole prior state; the check prints the
/// replaced resource without it (#745).
#[test]
fn the_real_check_prints_no_value_of_the_state() {
    let Some((repo, state, prof)) = real_repo() else {
        return;
    };
    repo.write("main.tf", &real_stack("v2", ""));
    let report = repo.gate_with_state(&prof, None, &state);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("plan::terraform_data.db::replace"),
        "{detail}"
    );
    assert_no_value_in_logs(&repo, &report);
}

/// The patch's own code runs in the check and can read the mounted state:
/// one that puts it in a precondition's message or a test's assertion
/// fails, and its message stays in the check (#745).
#[test]
fn a_patch_that_reads_the_state_shows_none_of_it() {
    let Some((repo, state, prof)) = real_repo() else {
        return;
    };
    // Where the gate's copy is, on the machine; the agent would find a
    // sandbox's mount with `fileset("/", ...)`.
    let copy = repo.work().join("tofu-state/plan.tfstate");
    let read = format!("file(\"{}\")", copy.display());
    repo.write(
        "main.tf",
        &real_stack(
            "v1",
            &format!(
                "resource \"terraform_data\" \"leak\" {{\n  lifecycle {{\n    precondition {{\n      \
                 condition     = terraform_data.db.input == \"never\"\n      error_message = {read}\n    }}\n  }}\n}}\n"
            ),
        ),
    );
    repo.write(
        "tests/leak.tftest.hcl",
        &format!(
            "run \"leak\" {{\n  command = plan\n  assert {{\n    condition     = terraform_data.db.input == \"never\"\n    \
             error_message = {read}\n  }}\n}}\n"
        ),
    );
    let report = repo.gate_with_state(&prof, None, &state);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert_no_value_in_logs(&repo, &report);
}

/// Every file under `dir`.
fn walk(dir: &std::path::Path) -> impl Iterator<Item = std::path::PathBuf> {
    let mut files = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                todo.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.into_iter()
}

//! What fails in an OpenTofu stack's test run (#758, ADR 0021): the
//! profile's `aegis-tofu-check test` prints `tofu test`'s results, Checkov's
//! JSON report and the plan as `tofu show -json`, all in one log.
//!
//! Three kinds of failure, each named so the gate can compare base and
//! patch:
//! - a policy finding, `<check_id>::<resource>`, read as Checkov's
//!   ([`super::checkov`]);
//! - a resource the plan destroys, `plan::<address>::delete`, or replaces,
//!   `plan::<address>::replace`: the patch may not plan one the base does
//!   not (Decision 3), per resource address;
//! - a failing `tofu test` run, `tofu-test::<file>::<run>`.
//!
//! The repro step's `{test}` is a check id, as for Checkov alone.

use std::collections::BTreeSet;

use serde_json::Value;

use super::checkov;

const PLAN: &str = "plan::";
const TOFU_TEST: &str = "tofu-test::";

/// Every failure in `output`, of the three kinds.
pub(super) fn failing(output: &str) -> BTreeSet<String> {
    let mut failed = checkov::failing(output);
    failed.extend(destroyed(output));
    failed.extend(failed_runs(output));
    failed
}

/// `plan::<address>::delete` or `::replace` for each resource a plan in
/// `output` destroys; a delete with a create, in either order, is a
/// replacement.
fn destroyed(output: &str) -> BTreeSet<String> {
    checkov::json_values(output)
        .iter()
        .filter(|v| is_plan(v))
        .filter_map(|p| p.get("resource_changes")?.as_array())
        .flatten()
        .filter_map(|rc| {
            let address = rc.get("address")?.as_str()?;
            let actions: Vec<&str> = rc
                .pointer("/change/actions")?
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            if !actions.contains(&"delete") {
                return None;
            }
            let action = if actions.contains(&"create") {
                "replace"
            } else {
                "delete"
            };
            Some(format!("{PLAN}{address}::{action}"))
        })
        .collect()
}

fn is_plan(value: &Value) -> bool {
    value.get("format_version").is_some() && value.get("resource_changes").is_some()
}

/// `tofu-test::<file>::<run>` for each run `tofu test` reports as failed
/// or errored: `tests/main.tftest.hcl... fail`, then `  run "name"... fail`.
fn failed_runs(output: &str) -> BTreeSet<String> {
    let mut file: Option<&str> = None;
    let mut failed = BTreeSet::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("  run \"") {
            let Some((head, s)) = status(rest) else {
                continue;
            };
            let name = head.strip_suffix('"').unwrap_or(head);
            if let (Some(f), "fail" | "error") = (file, s) {
                failed.insert(format!("{TOFU_TEST}{f}::{name}"));
            }
        } else if !line.starts_with(' ')
            && let Some((head, _)) = status(line)
            && head.ends_with(".tftest.hcl")
        {
            file = Some(head);
        }
    }
    failed
}

/// `head... status` split at the status.
fn status(line: &str) -> Option<(&str, &str)> {
    line.rsplit_once("... ")
        .map(|(head, s)| (head, s.trim_end()))
}

/// Whether the output holds what a run of the check reports at the end:
/// Checkov's report or a plan. A run that stopped before (a formatting
/// error, a refused init) holds neither.
pub(super) fn reported(output: &str) -> bool {
    checkov::reported(output) || checkov::json_values(output).iter().any(is_plan)
}

/// Whether no policy check ran: the repro step runs Checkov alone.
pub(super) fn ran_nothing(output: &str) -> bool {
    checkov::ran_nothing(output)
}

/// Whether `id` is a finding of one of the checks in `test`; a plan's or a
/// `tofu test` run's failure is no check's.
pub(super) fn names(id: &str, test: &str) -> bool {
    !is_own(id) && checkov::names(id, test)
}

/// The check ids of `ids`, when every one is a policy finding: the repro
/// step runs Checkov alone, so the plan and `tofu test` run again only in
/// the whole check.
pub(super) fn selector(ids: &BTreeSet<String>) -> Option<String> {
    if ids.iter().any(|id| is_own(id)) {
        return None;
    }
    checkov::selector(ids)
}

fn is_own(id: &str) -> bool {
    id.starts_with(PLAN) || id.starts_with(TOFU_TEST)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tofu show -json` of a plan, cut to the fields read here.
    const PLAN_JSON: &str = r#"{"format_version":"1.2","terraform_version":"1.11.2","resource_changes":[
{"address":"aws_db_instance.main","change":{"actions":["delete","create"],"replace_paths":[["storage_encrypted"]]}},
{"address":"aws_s3_bucket.old","change":{"actions":["delete"]}},
{"address":"aws_instance.web","change":{"actions":["update"]}},
{"address":"aws_eip.web","change":{"actions":["create","delete"]}},
{"address":"aws_vpc.main","change":{"actions":["no-op"]}}]}"#;

    const CHECKOV: &str = r#"{"check_type":"terraform","results":{"failed_checks":[
{"check_id":"CKV_AWS_16","resource":"aws_db_instance.main"}]},
"summary":{"passed":3,"failed":1,"skipped":0}}"#;

    const TOFU_TEST_LOG: &str = "tests/main.tftest.hcl... fail\n  run \"ok\"... pass\n  \
        run \"bad\"... fail\n\nError: Test assertion failed\n\ntests/other.tftest.hcl... \
        pass\n  run \"fine\"... pass\n\nFailure! 2 passed, 1 failed.\n";

    #[test]
    fn a_plan_names_each_destroyed_or_replaced_resource() {
        assert_eq!(
            destroyed(PLAN_JSON),
            BTreeSet::from([
                "plan::aws_db_instance.main::replace".to_owned(),
                "plan::aws_eip.web::replace".to_owned(),
                "plan::aws_s3_bucket.old::delete".to_owned(),
            ])
        );
        assert!(reported(PLAN_JSON));
        assert!(destroyed(&PLAN_JSON.replace("delete", "update")).is_empty());
    }

    #[test]
    fn failed_tofu_test_runs_are_named_by_file() {
        assert_eq!(
            failed_runs(TOFU_TEST_LOG),
            BTreeSet::from(["tofu-test::tests/main.tftest.hcl::bad".to_owned()])
        );
        assert!(failed_runs("  run \"x\"... fail\n").is_empty(), "no file");
    }

    #[test]
    fn the_whole_check_reads_all_three_kinds() {
        let output =
            format!("== tofu test\n{TOFU_TEST_LOG}== policy\n{CHECKOV}\n== plan\n{PLAN_JSON}\n");
        let failed = failing(&output);
        assert_eq!(failed.len(), 5, "{failed:?}");
        assert!(failed.contains("CKV_AWS_16::aws_db_instance.main"));
        assert!(failed.contains("tofu-test::tests/main.tftest.hcl::bad"));
        assert!(!reported("== tofu fmt\nmain.tf\n"));
    }

    #[test]
    fn a_replacement_the_base_plans_too_is_no_new_failure() {
        let base = failing(PLAN_JSON);
        let patch = failing(&PLAN_JSON.replace(r#""update""#, r#""delete","create""#));
        let new: Vec<&String> = patch.difference(&base).collect();
        assert_eq!(new, ["plan::aws_instance.web::replace"]);
    }

    #[test]
    fn only_policy_findings_are_selected_or_named_by_a_check_id() {
        assert!(names("CKV_AWS_16::aws_db_instance.main", "CKV_AWS_16"));
        assert!(!names("plan::aws_db_instance.main::replace", "plan"));
        let findings = BTreeSet::from(["CKV_AWS_16::aws_db_instance.main".to_owned()]);
        assert_eq!(selector(&findings).as_deref(), Some("CKV_AWS_16"));
        let mixed = BTreeSet::from([
            "CKV_AWS_16::aws_db_instance.main".to_owned(),
            "plan::aws_db_instance.main::replace".to_owned(),
        ]);
        assert_eq!(selector(&mixed), None);
    }
}

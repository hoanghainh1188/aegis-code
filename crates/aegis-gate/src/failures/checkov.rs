//! Failing policy checks from `checkov -o json` (#746, ADR 0021).
//!
//! Checkov prints one JSON report per framework it ran (an array of them
//! for several): `results.failed_checks[]` with each finding's `check_id`
//! and `resource`, and a `summary` with the counts. A run in which no check
//! applied, an id that names no check, prints the summary alone, all zero.
//! A failing check is `<check_id>::<resource>`, so the same check failing on
//! one more resource is a new failure. The repro step's `{test}` is a check
//! id, or several separated by commas, as `--check` takes them.

use std::collections::BTreeSet;

use serde_json::Value;

/// Every Checkov report in `output`, which may hold other lines around them
/// (a pipeline script's headings, another tool's messages): a JSON object
/// or array that starts a line.
fn reports(output: &str) -> Vec<Value> {
    json_values(output).into_iter().flat_map(flatten).collect()
}

/// Every JSON object or array in `output` that starts a line, whatever it
/// holds: OpenTofu's check prints a plan beside Checkov's reports (#758).
pub(super) fn json_values(output: &str) -> Vec<Value> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < output.len() {
        let rest = &output[at..];
        let line_end = rest.find('\n').map_or(rest.len(), |i| i + 1);
        let start = rest.trim_start_matches([' ', '\t']);
        if start.starts_with(['{', '[']) {
            let offset = at + (rest.len() - start.len());
            let mut stream = serde_json::Deserializer::from_str(&output[offset..]).into_iter();
            if let Some(Ok(value)) = stream.next() {
                found.push(value);
                at = offset + stream.byte_offset();
                continue;
            }
        }
        at += line_end;
    }
    found
}

/// The reports in `value`: itself, or each of an array's.
fn flatten(value: Value) -> Vec<Value> {
    let is_report = |v: &Value| v.get("summary").is_some() || v.get("checkov_version").is_some();
    match value {
        Value::Array(items) => items.into_iter().filter(is_report).collect(),
        v if is_report(&v) => vec![v],
        _ => Vec::new(),
    }
}

/// `<check_id>::<resource>` for each failed check.
pub(super) fn failing(output: &str) -> BTreeSet<String> {
    reports(output)
        .iter()
        .filter_map(|r| r.pointer("/results/failed_checks")?.as_array())
        .flatten()
        .filter_map(|c| {
            let id = c.get("check_id")?.as_str()?;
            let resource = c.get("resource").and_then(Value::as_str).unwrap_or("");
            Some(format!("{id}::{resource}"))
        })
        .collect()
}

/// Whether the output holds a Checkov report at all: a run that stopped
/// before Checkov (a refused `checkov:skip`, a formatting error) holds none.
pub(super) fn reported(output: &str) -> bool {
    !reports(output).is_empty()
}

/// Whether no check ran: no report, or every report counts nothing.
pub(super) fn ran_nothing(output: &str) -> bool {
    let counted = |r: &Value| {
        let summary = r.get("summary").unwrap_or(r);
        ["passed", "failed", "skipped"]
            .iter()
            .any(|k| summary.get(k).and_then(Value::as_u64).unwrap_or(0) > 0)
    };
    !reports(output).iter().any(counted)
}

/// Whether `id`, `<check_id>::<resource>`, is a finding of one of the
/// checks in `test`.
pub(super) fn names(id: &str, test: &str) -> bool {
    let check = id.split_once("::").map_or(id, |(check, _)| check);
    test.split(',').map(str::trim).any(|t| t == check)
}

/// The check ids of `ids`, comma-separated, as `--check` takes them.
pub(super) fn selector(ids: &BTreeSet<String>) -> Option<String> {
    let checks: BTreeSet<&str> = ids
        .iter()
        .map(|id| id.split_once("::").map_or(id.as_str(), |(check, _)| check))
        .collect();
    Some(checks.into_iter().collect::<Vec<_>>().join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `checkov -o json --check CKV_AWS_24` on a stack that fails it, cut
    /// to the fields read here.
    const ONE_FAILED: &str = r#"{
    "check_type": "terraform",
    "results": {
        "failed_checks": [
            {
                "check_id": "CKV_AWS_24",
                "check_name": "Ensure no security groups allow ingress from 0.0.0.0:0 to port 22",
                "file_path": "/network.tf",
                "resource": "aws_security_group.web"
            }
        ]
    },
    "summary": {"passed": 0, "failed": 1, "skipped": 0, "parsing_errors": 0,
                "resource_count": 15, "checkov_version": "3.4.3"}
}"#;

    const PASSED: &str = r#"{
    "check_type": "terraform",
    "results": {"failed_checks": []},
    "summary": {"passed": 2, "failed": 0, "skipped": 0, "parsing_errors": 0,
                "resource_count": 15, "checkov_version": "3.4.3"}
}"#;

    /// `--check CKV_NOPE_1`: no check has that id.
    const NOTHING: &str = r#"{
    "passed": 0,
    "failed": 0,
    "skipped": 0,
    "parsing_errors": 0,
    "resource_count": 0,
    "checkov_version": "3.4.3"
}"#;

    #[test]
    fn a_failed_check_is_named_with_its_resource() {
        let failed = failing(ONE_FAILED);
        assert_eq!(
            failed,
            BTreeSet::from(["CKV_AWS_24::aws_security_group.web".to_owned()])
        );
        assert!(names("CKV_AWS_24::aws_security_group.web", "CKV_AWS_24"));
        assert!(names(
            "CKV_AWS_24::aws_security_group.web",
            "CKV_AWS_79, CKV_AWS_24"
        ));
        assert!(!names("CKV_AWS_24::aws_security_group.web", "CKV_AWS_2"));
        assert!(!ran_nothing(ONE_FAILED));
    }

    #[test]
    fn a_pass_fails_nothing_and_ran_a_check() {
        assert!(failing(PASSED).is_empty());
        assert!(reported(PASSED));
        assert!(!ran_nothing(PASSED));
    }

    #[test]
    fn an_unknown_check_id_runs_nothing() {
        assert!(failing(NOTHING).is_empty());
        assert!(reported(NOTHING));
        assert!(ran_nothing(NOTHING));
    }

    #[test]
    fn a_check_that_newly_fails_on_another_resource_is_a_new_failure() {
        let base = failing(ONE_FAILED);
        let patch = failing(&ONE_FAILED.replace(
            "\"resource\": \"aws_security_group.web\"",
            "\"resource\": \"aws_security_group.web\"}, {\"check_id\": \"CKV_AWS_24\", \
             \"resource\": \"aws_security_group.admin\"",
        ));
        let new: Vec<&String> = patch.difference(&base).collect();
        assert_eq!(new, ["CKV_AWS_24::aws_security_group.admin"]);
    }

    #[test]
    fn reports_are_read_among_a_pipeline_s_own_lines_and_in_arrays() {
        let output = format!(
            "== tofu fmt\n== policy\n{ONE_FAILED}\n== helm\n[\n{PASSED},\n{ONE_FAILED}\n]\nEXIT 1\n"
        );
        assert_eq!(failing(&output).len(), 1);
        assert_eq!(reports(&output).len(), 3);
        assert!(!reported(
            "== tofu fmt\nmain.tf\ninline checkov:skip is not allowed\n"
        ));
        assert!(ran_nothing("checks: 0\n"));
        assert!(failing("{ not json\n").is_empty());
    }

    #[test]
    fn the_selector_lists_each_check_once() {
        let ids = BTreeSet::from([
            "CKV_AWS_24::aws_security_group.web".to_owned(),
            "CKV_AWS_24::aws_security_group.admin".to_owned(),
            "CKV_K8S_20::Deployment.default.web".to_owned(),
        ]);
        assert_eq!(selector(&ids).as_deref(), Some("CKV_AWS_24,CKV_K8S_20"));
    }
}

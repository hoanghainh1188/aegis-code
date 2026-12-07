//! Failing nodes from `dbt build` / `dbt test` output (#737).
//!
//! dbt's end-of-run summary names each node that failed or errored as
//! `[ERROR]: in <kind> <name> (<path>)`, its message on the lines below.
//! A run that stops before any node (a compilation error) prints no
//! `Done.` line. A selector that matches nothing exits 0 with `Nothing to
//! do.`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;

use super::DID_NOT_FINISH;

fn header_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[ERROR\]: in (test|unit_test|model|seed|snapshot) (\S+) \(")
            .expect("valid dbt regex")
    })
}

/// One node of the summary: its kind, its name, and whether it failed for
/// want of a relation an upstream node builds (a fresh database), not on
/// its own account.
struct Failure {
    kind: String,
    name: String,
    missing_relation: bool,
}

fn summary(output: &str) -> Vec<Failure> {
    let mut failures: Vec<Failure> = Vec::new();
    for line in output.lines() {
        if let Some(cap) = header_re().captures(line) {
            failures.push(Failure {
                kind: cap[1].to_owned(),
                name: cap[2].to_owned(),
                missing_relation: false,
            });
        } else if line.contains("Done. PASS=") {
            break;
        } else if let Some(last) = failures.last_mut()
            && (line.contains("does not exist") || line.contains("doesn't exist"))
        {
            last.missing_relation = true;
        }
    }
    failures
}

fn finished(output: &str) -> bool {
    output.contains("Done. PASS=") || ran_nothing(output)
}

/// Every node the run reports failing, and [`DID_NOT_FINISH`] when it
/// stopped before running any (a project that does not compile).
pub(crate) fn failing(output: &str) -> BTreeSet<String> {
    let mut failed: BTreeSet<String> = summary(output).into_iter().map(|f| f.name).collect();
    if !finished(output) {
        failed.insert(format!("dbt::{DID_NOT_FINISH}"));
    }
    failed
}

/// [`failing`] on the base revision of the repro step: the gate builds the
/// base in a fresh directory, so a node whose relation is not there failed
/// because the selector did not build it, not because of the issue.
pub(crate) fn failing_on_base(output: &str) -> BTreeSet<String> {
    summary(output)
        .into_iter()
        .filter(|f| !f.missing_relation)
        .map(|f| f.name)
        .collect()
}

/// The nodes the run reports failing, in the summary's order, each as
/// `(kind, name)`: `test`, `unit_test`, `model`, `seed` or `snapshot`
/// (#762). Empty for a run that stopped before any node: see
/// [`stopped_before_tests`].
pub(crate) fn failed_nodes(output: &str) -> Vec<(String, String)> {
    summary(output)
        .into_iter()
        .map(|f| (f.kind, f.name))
        .collect()
}

/// Whether a data test or unit test the selection ran failed on its own
/// account (#737): a failing test dbt reached, not a model, seed or
/// snapshot that did not build, nor a relation the selector left out.
pub(crate) fn a_test_failed(output: &str) -> bool {
    summary(output)
        .iter()
        .any(|f| !f.missing_relation && matches!(f.kind.as_str(), "test" | "unit_test"))
}

/// The node a selector names, without its graph operators: `+name`,
/// `2+name`, `name+`, `name+1`, `@name`.
fn node(selector: &str) -> &str {
    let s = selector.trim();
    let s = s.strip_prefix('@').unwrap_or(s);
    let s = match s.split_once('+') {
        Some((depth, rest)) if depth.chars().all(|c| c.is_ascii_digit()) => rest,
        _ => s,
    };
    match s.rsplit_once('+') {
        Some((name, depth)) if depth.chars().all(|c| c.is_ascii_digit()) => name,
        _ => s,
    }
}

/// Whether `id`, a failing node, is the node `test` selects, given as a
/// dbt selector (`--select`), graph operators and all.
pub(crate) fn names(id: &str, test: &str) -> bool {
    let name = node(test);
    !name.is_empty() && id == name
}

/// One `--select` value for `ids`: dbt takes a space-separated union.
pub(crate) fn selector(ids: &BTreeSet<String>) -> Option<String> {
    Some(ids.iter().cloned().collect::<Vec<_>>().join(" "))
}

/// Whether the run stopped before any node, as a project that does not
/// compile does (#765).
pub(crate) fn stopped_before_tests(output: &str) -> bool {
    !finished(output)
}

pub(crate) fn ran_nothing(output: &str) -> bool {
    output.contains("Nothing to do.")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// dbt-03's base: the unit test fails, its model and the tests after
    /// it are skipped.
    const UNIT_TEST_FAILS: &str = "\
10:24:08  20 of 24 FAIL 1 customers::lifetime_value_leaves_out_returns ................... [FAIL 1 in 0.05s]
10:24:08  21 of 24 SKIP relation main.customers .......................................... [SKIP]
10:24:08  Completed with 1 error, 0 partial successes, and 0 warnings:
10:24:08
10:24:08  [ERROR]: in unit_test lifetime_value_leaves_out_returns (models/marts/schema.yml)
10:24:08

actual differs from expected:

@@ ,customer_id,number_of_orders,customer_lifetime_value
→  ,1          ,3→1             ,10.0

10:24:08    compiled code at target/compiled/shop/models/marts/schema.yml/models/marts/lifetime_value_leaves_out_returns.sql
10:24:08
10:24:08  Done. PASS=19 WARN=0 ERROR=1 SKIP=4 NO-OP=0 REUSED=0 TOTAL=24
";

    /// dbt-02's base: a data test errors on a cast in the model it reads.
    const DATA_TEST_ERRORS: &str = "\
10:18:23  [ERROR]: in test assert_stg_orders_dates_day_first (tests/assert_stg_orders_dates_day_first.sql)
10:18:23    Runtime Error in test assert_stg_orders_dates_day_first (tests/assert_stg_orders_dates_day_first.sql)
  Conversion Error: invalid date field format: \"09/03/2026\", expected format is (YYYY-MM-DD) when casting from source column order_date
10:18:23  Done. PASS=10 WARN=0 ERROR=1 SKIP=0 NO-OP=0 REUSED=0 TOTAL=11
";

    /// A test selected without its upstream, on a fresh database.
    const NO_RELATION: &str = "\
10:47:43  [ERROR]: in unit_test lifetime_value_leaves_out_returns (models/marts/schema.yml)
10:47:43    Compilation Error in model orders (models/marts/schema.yml)
  Not able to get columns for unit test 'orders' from relation \"shop\".\"main\".\"orders\" because the relation doesn't exist
10:47:43  [ERROR]: in test not_null_customers_customer_id (models/marts/schema.yml)
  Catalog Error: Table with name customers does not exist!
10:47:43  Done. PASS=0 WARN=0 ERROR=2 SKIP=0 NO-OP=0 REUSED=0 TOTAL=2
";

    /// dbt-05's base: the project does not compile.
    const DOES_NOT_COMPILE: &str = "\
10:28:01  [ERROR]: Encountered an error:
Compilation Error
  Model 'model.shop.orders' (models/marts/orders.sql) depends on a node named 'stg_payment' which was not found
";

    const MODEL_ERRORS: &str = "\
10:16:58  [ERROR]: in model stg_payments (models/staging/stg_payments.sql)
  Binder Error: Referenced column \"amount\" not found in FROM clause!
10:16:59  Done. PASS=2 WARN=0 ERROR=1 SKIP=5 NO-OP=0 REUSED=0 TOTAL=8
";

    fn set(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn reads_failing_nodes_from_the_summary() {
        assert_eq!(
            failing(UNIT_TEST_FAILS),
            set(&["lifetime_value_leaves_out_returns"])
        );
        assert_eq!(
            failing(DATA_TEST_ERRORS),
            set(&["assert_stg_orders_dates_day_first"])
        );
        assert_eq!(failing(MODEL_ERRORS), set(&["stg_payments"]));
    }

    #[test]
    fn a_run_that_does_not_compile_did_not_finish() {
        assert_eq!(failing(DOES_NOT_COMPILE), set(&["dbt::<did not finish>"]));
        assert!(failing_on_base(DOES_NOT_COMPILE).is_empty());
        assert!(!a_test_failed(DOES_NOT_COMPILE));
    }

    #[test]
    fn a_missing_relation_fails_the_build_but_not_the_reproduction() {
        assert_eq!(
            failing(NO_RELATION),
            set(&[
                "lifetime_value_leaves_out_returns",
                "not_null_customers_customer_id"
            ])
        );
        assert!(failing_on_base(NO_RELATION).is_empty());
        assert!(!a_test_failed(NO_RELATION));
    }

    #[test]
    fn only_a_failing_test_counts_for_the_selection() {
        assert!(a_test_failed(UNIT_TEST_FAILS));
        assert!(a_test_failed(DATA_TEST_ERRORS));
        assert!(!a_test_failed(MODEL_ERRORS));
        assert!(!a_test_failed(
            "10:00:00  Done. PASS=8 WARN=0 ERROR=0 SKIP=0 TOTAL=8\n"
        ));
    }

    #[test]
    fn names_a_node_through_graph_operators() {
        let id = "lifetime_value_leaves_out_returns";
        for test in [
            id,
            "+lifetime_value_leaves_out_returns",
            "2+lifetime_value_leaves_out_returns",
            "lifetime_value_leaves_out_returns+",
            "lifetime_value_leaves_out_returns+1",
            "@lifetime_value_leaves_out_returns",
            "+lifetime_value_leaves_out_returns+",
        ] {
            assert!(names(id, test), "{test}");
        }
        assert!(!names(id, "+customers"));
        assert!(!names(id, "lifetime_value"));
        assert!(!names(id, "+"));
    }

    #[test]
    fn nothing_to_do_ran_nothing() {
        let out = "10:15:31  [WARNING]: Nothing to do. Try checking your model configs and model specification args\n";
        assert!(ran_nothing(out));
        assert!(failing(out).is_empty());
        assert!(!ran_nothing(UNIT_TEST_FAILS));
    }

    #[test]
    fn selects_failing_nodes_as_a_union() {
        assert_eq!(selector(&set(&["b", "a"])).as_deref(), Some("a b"));
    }
    #[test]
    fn a_project_that_does_not_compile_ran_no_node() {
        assert!(stopped_before_tests(DOES_NOT_COMPILE));
        for ran in [UNIT_TEST_FAILS, DATA_TEST_ERRORS, NO_RELATION, MODEL_ERRORS] {
            assert!(!stopped_before_tests(ran));
        }
        assert!(!stopped_before_tests(
            "10:00:00  Nothing to do. Try checking your model configs\n"
        ));
    }
}

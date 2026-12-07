//! A dbt build that fails on upstream data, not on code (#762, ADR 0022
//! prerequisite 3).
//!
//! When the base's build fails first on a generic data test of a seed, a
//! source or a staging model, and no model, seed, snapshot or unit test
//! fails, the code builds and does what it says: a feed sent a value the
//! contract does not allow. The fix is the data's, or the contract's, and
//! a person decides which; aegis does not widen a contract on its own. The
//! ticket goes to the diagnosis lane with the failing rows, which `dbt
//! show` previews from the database the build left.

use serde_json::Value;

use crate::dbt_manifest::{MANIFEST, generic_test, text};
use crate::failures::dbt::{failed_nodes, stopped_before_tests};

/// Failing rows shown in the report, at most.
pub const MAX_ROWS: usize = 20;

/// What a data test tests, upstream of the transformations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upstream {
    Seed,
    Source,
    /// A model under `staging/`, or named `stg_*`: by dbt's conventions,
    /// a feed renamed and cast, no business logic.
    Staging,
}

impl Upstream {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Seed => "seed",
            Self::Source => "source",
            Self::Staging => "staging model",
        }
    }
}

/// The data test the base's build fails on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataContractFailure {
    /// dbt's name of the test, as the build reports it.
    pub test: String,
    /// What it tests, as the gate names it (`stg_orders.status:accepted_values`).
    pub key: String,
    /// The node it tests (`stg_orders`, `raw.orders`).
    pub node: String,
    pub upstream: Upstream,
}

/// Where `dbt parse` writes the manifest, from the project directory.
pub const MANIFEST_PATH: &str = MANIFEST;

/// The data test the base's `dbt build` output fails on first, when the
/// failure is the data's: a generic test of a seed, a source or a staging
/// model, with nothing but data tests failing. `manifest` is what `dbt
/// parse` wrote for the same revision.
pub fn data_contract_failure(build_output: &str, manifest: &str) -> Option<DataContractFailure> {
    if stopped_before_tests(build_output) {
        return None;
    }
    let failed = failed_nodes(build_output);
    // A model, seed or snapshot that does not build, or a unit test that
    // fails, is the code's: the fix loop takes it.
    if failed.iter().any(|(kind, _)| kind != "test") {
        return None;
    }
    let (_, first) = failed.first()?;
    let manifest: Value = serde_json::from_str(manifest).ok()?;
    let (key, target) = generic_test(&manifest, first)?;
    let upstream = upstream(&manifest, &target)?;
    Some(DataContractFailure {
        test: first.clone(),
        key,
        node: target.splitn(3, '.').nth(2).unwrap_or(&target).to_owned(),
        upstream,
    })
}

/// What `unique_id` is, when it is upstream of the transformations.
fn upstream(manifest: &Value, unique_id: &str) -> Option<Upstream> {
    match unique_id.split('.').next()? {
        "seed" => Some(Upstream::Seed),
        "source" => Some(Upstream::Source),
        "model" => {
            let node = manifest.get("nodes")?.get(unique_id);
            let name = node
                .and_then(|n| text(n, "name"))
                .or_else(|| unique_id.rsplit('.').next())?;
            let path = node
                .and_then(|n| text(n, "original_file_path").or_else(|| text(n, "path")))
                .unwrap_or_default();
            let staging = name.starts_with("stg_")
                || path.starts_with("staging/")
                || path.contains("/staging/");
            staging.then_some(Upstream::Staging)
        }
        _ => None,
    }
}

/// `dbt show` for `test`, from the build's command: its first `build` or
/// `test` argument becomes `show`, with the test selected and at most
/// [`MAX_ROWS`] rows. `None` when the command has neither.
pub fn show_command(build: &[String], test: &str) -> Option<Vec<String>> {
    let at = build.iter().position(|a| a == "build" || a == "test")?;
    let mut argv = build.to_vec();
    argv[at] = "show".into();
    // `show` takes a single node: a selection of the build's goes.
    if let Some(s) = argv.iter().position(|a| a == "--select" || a == "-s") {
        argv.drain(s..(s + 2).min(argv.len()));
    }
    argv.extend([
        "--select".into(),
        test.into(),
        "--limit".into(),
        MAX_ROWS.to_string(),
    ]);
    Some(argv)
}

/// The rows of `dbt show`'s preview: its table, header and all, as dbt
/// prints it. `None` when the output has no table.
pub fn failing_rows(show_output: &str) -> Option<Vec<String>> {
    let rows: Vec<String> = show_output
        .lines()
        .skip_while(|l| !l.contains("Previewing node"))
        .map(str::trim)
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .take(MAX_ROWS + 2)
        .map(str::to_owned)
        .collect();
    (!rows.is_empty()).then_some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The manifest of `tests/fixtures/dbt-shop`, the parts read here.
    const MANIFEST_JSON: &str = r#"{
  "nodes": {
    "seed.shop.raw_orders": {"resource_type": "seed", "name": "raw_orders"},
    "model.shop.stg_orders": {"resource_type": "model", "name": "stg_orders",
      "original_file_path": "models/staging/stg_orders.sql"},
    "model.shop.customers": {"resource_type": "model", "name": "customers",
      "original_file_path": "models/marts/customers.sql"},
    "test.shop.accepted_values_stg_orders_status.1a": {
      "resource_type": "test", "name": "accepted_values_stg_orders_status",
      "attached_node": "model.shop.stg_orders", "column_name": "status",
      "test_metadata": {"name": "accepted_values", "namespace": null,
        "kwargs": {"values": ["placed", "shipped"], "column_name": "status"}},
      "config": {"severity": "ERROR"}},
    "test.shop.not_null_raw_orders_id.2b": {
      "resource_type": "test", "name": "not_null_raw_orders_id",
      "attached_node": "seed.shop.raw_orders", "column_name": "id",
      "test_metadata": {"name": "not_null", "kwargs": {"column_name": "id"}},
      "config": {}},
    "test.shop.source_not_null_raw_payments_amount.3c": {
      "resource_type": "test", "name": "source_not_null_raw_payments_amount",
      "depends_on": {"nodes": ["source.shop.raw.payments"]}, "column_name": "amount",
      "test_metadata": {"name": "not_null", "kwargs": {"column_name": "amount"}},
      "config": {}},
    "test.shop.unique_customers_customer_id.4d": {
      "resource_type": "test", "name": "unique_customers_customer_id",
      "attached_node": "model.shop.customers", "column_name": "customer_id",
      "test_metadata": {"name": "unique", "kwargs": {"column_name": "customer_id"}},
      "config": {}},
    "test.shop.assert_no_negative_orders": {
      "resource_type": "test", "name": "assert_no_negative_orders",
      "original_file_path": "tests/assert_no_negative_orders.sql",
      "attached_node": "model.shop.stg_orders", "test_metadata": null, "config": {}}
  }
}"#;

    fn build(failures: &[(&str, &str)]) -> String {
        let mut out = String::from("10:24:08  Completed with errors:\n10:24:08\n");
        for (kind, name) in failures {
            out.push_str(&format!(
                "10:24:08  [ERROR]: in {kind} {name} (models/staging/schema.yml)\n\
                 10:24:08    Got 1 result, configured to fail if != 0\n"
            ));
        }
        out.push_str("10:24:08  Done. PASS=20 WARN=0 ERROR=1 SKIP=3 NO-OP=0 TOTAL=24\n");
        out
    }

    fn found(failures: &[(&str, &str)]) -> Option<DataContractFailure> {
        data_contract_failure(&build(failures), MANIFEST_JSON)
    }

    #[test]
    fn a_data_test_of_a_staging_model_is_the_data_s() {
        // dbt-07: a feed sent `on_hold`, the contract has no such status.
        let got = found(&[("test", "accepted_values_stg_orders_status")]).unwrap();
        assert_eq!(got.key, "stg_orders.status:accepted_values");
        assert_eq!(got.node, "stg_orders");
        assert_eq!(got.upstream, Upstream::Staging);
        assert_eq!(got.test, "accepted_values_stg_orders_status");
    }

    #[test]
    fn data_tests_of_a_seed_or_a_source_are_the_data_s() {
        let seed = found(&[("test", "not_null_raw_orders_id")]).unwrap();
        assert_eq!(
            (seed.upstream, seed.node.as_str()),
            (Upstream::Seed, "raw_orders")
        );
        let source = found(&[("test", "source_not_null_raw_payments_amount")]).unwrap();
        assert_eq!(
            (source.upstream, source.node.as_str()),
            (Upstream::Source, "raw.payments")
        );
    }

    #[test]
    fn what_the_code_does_goes_to_the_fix_loop() {
        // dbt-01, dbt-02: a staging model does not build on the new feed.
        assert_eq!(found(&[("model", "stg_payments")]), None);
        // dbt-03, dbt-04: a mart's test or unit test.
        assert_eq!(found(&[("test", "unique_customers_customer_id")]), None);
        assert_eq!(
            found(&[("unit_test", "lifetime_value_leaves_out_returns")]),
            None
        );
        // A data test fails, but so does a model: the code is not clean.
        assert_eq!(
            found(&[
                ("test", "accepted_values_stg_orders_status"),
                ("model", "customers")
            ]),
            None
        );
        // A singular test is SQL of the repo's, not a contract of a feed.
        assert_eq!(found(&[("test", "assert_no_negative_orders")]), None);
        // A test the manifest does not have, a green build, no manifest.
        assert_eq!(found(&[("test", "gone")]), None);
        assert_eq!(found(&[]), None);
        assert_eq!(
            data_contract_failure(&build(&[("test", "not_null_raw_orders_id")]), "{}"),
            None
        );
    }

    #[test]
    fn a_build_that_stopped_before_any_node_is_not_the_data_s() {
        // dbt-05: a project that does not compile prints no summary.
        let output = "Encountered an error:\nCompilation Error in model orders\n";
        assert_eq!(data_contract_failure(output, MANIFEST_JSON), None);
    }

    #[test]
    fn the_first_failing_test_decides() {
        let got = found(&[
            ("test", "not_null_raw_orders_id"),
            ("test", "unique_customers_customer_id"),
        ])
        .unwrap();
        assert_eq!(got.upstream, Upstream::Seed);
        assert_eq!(
            found(&[
                ("test", "unique_customers_customer_id"),
                ("test", "not_null_raw_orders_id"),
            ]),
            None
        );
    }

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn show_is_the_build_command_on_one_test() {
        let build = argv(&["dbt", "build", "--profiles-dir", ".", "--no-use-colors"]);
        assert_eq!(
            show_command(&build, "accepted_values_stg_orders_status").unwrap(),
            argv(&[
                "dbt",
                "show",
                "--profiles-dir",
                ".",
                "--no-use-colors",
                "--select",
                "accepted_values_stg_orders_status",
                "--limit",
                "20"
            ])
        );
        let selected = argv(&["dbt", "test", "--select", "staging", "--target", "ci"]);
        assert_eq!(
            show_command(&selected, "t").unwrap(),
            argv(&[
                "dbt", "show", "--target", "ci", "--select", "t", "--limit", "20"
            ])
        );
        assert_eq!(show_command(&argv(&["make", "check"]), "t"), None);
    }

    #[test]
    fn the_rows_are_show_s_table() {
        let output = "\
10:22:53  Running with dbt=1.10.0
10:22:53  Concurrency: 1 threads (target='dev')
10:22:53
10:22:53  Previewing node 'accepted_values_stg_orders_status':
| value_field | n_records |
| ----------- | --------- |
| on_hold     |         1 |

";
        assert_eq!(
            failing_rows(output).unwrap(),
            [
                "| value_field | n_records |",
                "| ----------- | --------- |",
                "| on_hold     |         1 |"
            ]
        );
        assert_eq!(failing_rows("10:22:53  Encountered an error"), None);
        let many: String = std::iter::once("Previewing node 'x':\n".to_owned())
            .chain((0..40).map(|i| format!("| {i} |\n")))
            .collect();
        assert_eq!(failing_rows(&many).unwrap().len(), MAX_ROWS + 2);
    }
}

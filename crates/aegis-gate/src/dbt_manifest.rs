//! A dbt project's tests as `dbt parse` writes them in
//! `target/manifest.json`, compared between the base and the patch (#761,
//! ADR 0022 prerequisite 2).
//!
//! A generic data test lives in YAML and dbt derives its name from its
//! arguments: widening `accepted_values` renames the test, and deleting it
//! leaves nothing to fail. The failing-test comparison sees neither, so
//! the gate compares the tests themselves. Read from the manifest, a test
//! is what dbt parsed: reformatting the YAML, or moving a test between
//! `tests:` and `data_tests:`, changes nothing.

use std::collections::BTreeMap;

use serde_json::Value;

/// Where `dbt parse` writes the manifest, from the project directory.
pub(crate) const MANIFEST: &str = "target/manifest.json";

/// The settings of a test that decide whether it fails: changing any of
/// them is changing the test.
const CONFIG: &[&str] = &[
    "enabled",
    "severity",
    "where",
    "warn_if",
    "error_if",
    "fail_calc",
    "limit",
];

/// One test of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Test {
    /// dbt's name of the test, as `dbt build` reports it.
    name: String,
    /// What it checks, as canonical JSON: two tests with the same value
    /// check the same thing.
    value: String,
}

/// The project's tests, grouped by what they test: a generic test by
/// node, column and kind (`stg_orders.status:accepted_values`), a
/// singular test by its file, a unit test by model and name.
#[derive(Debug, Default)]
pub(crate) struct Tests(BTreeMap<String, Vec<Test>>);

/// A test of the base that the patch removes or changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    /// What the test tests: the name to declare it by.
    pub key: String,
    /// dbt's name of the base's test.
    pub name: String,
    pub removed: bool,
}

impl Change {
    /// Whether the agent declared it in `allowed_test_changes`: by its
    /// key, by dbt's name, or by the singular test's file.
    pub(crate) fn declared_by(&self, allowed: &str) -> bool {
        let allowed = allowed.trim();
        allowed == self.key || allowed == self.name
    }
}

/// The tests of a manifest; an error when it is not one.
pub(crate) fn read(json: &str) -> Result<Tests, String> {
    let manifest: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let nodes = manifest
        .get("nodes")
        .and_then(Value::as_object)
        .ok_or("no `nodes` in the manifest")?;
    let mut tests: BTreeMap<String, Vec<Test>> = BTreeMap::new();
    let tested = nodes
        .values()
        .filter(|n| n.get("resource_type").and_then(Value::as_str) == Some("test"))
        .filter_map(test_node);
    let unit = manifest
        .get("unit_tests")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|u| u.values())
        .filter_map(unit_test);
    for (key, test) in tested.chain(unit) {
        tests.entry(key).or_default().push(test);
    }
    Ok(Tests(tests))
}

pub(crate) fn text<'a>(node: &'a Value, field: &str) -> Option<&'a str> {
    node.get(field).and_then(Value::as_str)
}

/// A data test: generic (`test_metadata`) or singular (a SQL file).
fn test_node(node: &Value) -> Option<(String, Test)> {
    let name = text(node, "name")?.to_owned();
    let config = config_of(node);
    let Some(meta) = node.get("test_metadata").filter(|m| !m.is_null()) else {
        // Singular: the file is the test; its checksum, what it checks.
        let file = text(node, "original_file_path")?.to_owned();
        let checksum = node.pointer("/checksum/checksum").cloned();
        let value = canonical(&serde_json::json!({ "sql": checksum, "config": config }));
        return Some((file, Test { name, value }));
    };
    let kind = match text(meta, "namespace") {
        Some(ns) => format!("{ns}.{}", text(meta, "name")?),
        None => text(meta, "name")?.to_owned(),
    };
    let target = text(node, "attached_node")
        .or_else(|| node.pointer("/depends_on/nodes/0").and_then(Value::as_str))
        .map(short)
        .unwrap_or_default();
    let key = match text(node, "column_name") {
        Some(column) => format!("{target}.{column}:{kind}"),
        None => format!("{target}:{kind}"),
    };
    let mut kwargs = meta.get("kwargs").cloned().unwrap_or(Value::Null);
    if let Some(args) = kwargs.as_object_mut() {
        // The node and column are the key; `model` is a Jinja wrapper of
        // the node.
        args.remove("model");
        args.remove("column_name");
    }
    let value = canonical(&serde_json::json!({ "args": kwargs, "config": config }));
    Some((key, Test { name, value }))
}

/// A generic data test of `manifest`, by dbt's name (#762): its key
/// (`stg_orders.status:accepted_values`) and the unique id of the node it
/// tests. `None` for a singular test, a unit test, or a name the manifest
/// does not have.
pub(crate) fn generic_test(manifest: &Value, name: &str) -> Option<(String, String)> {
    let node = manifest
        .get("nodes")?
        .as_object()?
        .values()
        .find(|n| text(n, "resource_type") == Some("test") && text(n, "name") == Some(name))?;
    node.get("test_metadata").filter(|m| !m.is_null())?;
    let target = text(node, "attached_node")
        .or_else(|| node.pointer("/depends_on/nodes/0").and_then(Value::as_str))?
        .to_owned();
    let (key, _) = test_node(node)?;
    Some((key, target))
}

/// A unit test: the rows it gives and the rows it expects.
fn unit_test(node: &Value) -> Option<(String, Test)> {
    let name = text(node, "name")?.to_owned();
    let model = text(node, "model").unwrap_or_default();
    let value = canonical(&serde_json::json!({
        "given": node.get("given"),
        "expect": node.get("expect"),
        "overrides": node.get("overrides"),
        "config": config_of(node),
    }));
    Some((format!("{model}:unit_test:{name}"), Test { name, value }))
}

fn config_of(node: &Value) -> Value {
    let config = node.get("config");
    CONFIG
        .iter()
        .filter_map(|k| Some(((*k).to_owned(), config?.get(k)?.clone())))
        .filter(|(_, v)| !v.is_null())
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// `model.shop.stg_orders` → `stg_orders`; `source.shop.raw.orders` →
/// `raw.orders`.
pub(crate) fn short(unique_id: &str) -> String {
    unique_id
        .splitn(3, '.')
        .nth(2)
        .unwrap_or(unique_id)
        .to_owned()
}

/// JSON with every object's keys sorted, whatever the map's order.
pub(crate) fn canonical(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let ordered: BTreeMap<&String, Value> =
                    map.iter().map(|(k, v)| (k, sorted(v))).collect();
                Value::Object(ordered.into_iter().map(|(k, v)| (k.clone(), v)).collect())
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    sorted(value).to_string()
}

/// The tests of `base` the patch no longer has as they were: each base
/// test with no test of the same value under its key. Added tests are not
/// changes.
pub(crate) fn changes(base: &Tests, patched: &Tests) -> Vec<Change> {
    let mut out = Vec::new();
    for (key, tests) in &base.0 {
        let mut left: Vec<&Test> = patched.0.get(key).into_iter().flatten().collect();
        let mut gone = Vec::new();
        for test in tests {
            match left.iter().position(|t| t.value == test.value) {
                Some(i) => {
                    left.swap_remove(i);
                }
                None => gone.push(test),
            }
        }
        // A test under the same key with other values: the test changed.
        let removed = left.is_empty();
        out.extend(gone.into_iter().map(|t| Change {
            key: key.clone(),
            name: t.name.clone(),
            removed,
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of a dbt manifest the gate reads, as `dbt parse` writes
    /// them: a generic test on a column, one on a model, a singular test,
    /// a unit test and a model.
    fn manifest(values: &str, severity: &str, singular_sum: &str, expect: &str) -> String {
        format!(
            r#"{{
  "metadata": {{"dbt_version": "1.10.0"}},
  "nodes": {{
    "model.shop.stg_orders": {{"resource_type": "model", "name": "stg_orders"}},
    "test.shop.accepted_values_stg_orders_status__x.1a2b": {{
      "resource_type": "test",
      "name": "accepted_values_stg_orders_status__x",
      "original_file_path": "models/staging/schema.yml",
      "attached_node": "model.shop.stg_orders",
      "column_name": "status",
      "test_metadata": {{
        "name": "accepted_values",
        "namespace": null,
        "kwargs": {{
          "values": [{values}],
          "column_name": "status",
          "model": "{{{{ get_where_subquery(ref('stg_orders')) }}}}"
        }}
      }},
      "config": {{"enabled": true, "severity": "{severity}", "where": null, "tags": []}},
      "checksum": {{"name": "none", "checksum": ""}}
    }},
    "test.shop.dbt_utils_unique_combination_of_columns_orders.3c4d": {{
      "resource_type": "test",
      "name": "dbt_utils_unique_combination_of_columns_orders",
      "original_file_path": "models/marts/schema.yml",
      "attached_node": "model.shop.orders",
      "column_name": null,
      "test_metadata": {{
        "name": "unique_combination_of_columns",
        "namespace": "dbt_utils",
        "kwargs": {{"combination_of_columns": ["order_id", "day"]}}
      }},
      "config": {{"enabled": true, "severity": "ERROR"}}
    }},
    "test.shop.assert_positive_amounts": {{
      "resource_type": "test",
      "name": "assert_positive_amounts",
      "original_file_path": "tests/assert_positive_amounts.sql",
      "test_metadata": null,
      "config": {{"enabled": true, "severity": "ERROR"}},
      "checksum": {{"name": "sha256", "checksum": "{singular_sum}"}}
    }}
  }},
  "unit_tests": {{
    "unit_test.shop.customers.ltv_leaves_out_returns": {{
      "name": "ltv_leaves_out_returns",
      "model": "customers",
      "given": [{{"input": "ref('orders')", "rows": [{{"id": 1}}]}}],
      "expect": {{"rows": [{{"ltv": {expect}}}]}},
      "overrides": null,
      "config": {{"enabled": true}}
    }}
  }}
}}"#
        )
    }

    fn base() -> String {
        manifest(r#""placed", "shipped""#, "ERROR", "aa11", "10.0")
    }

    fn diff(base: &str, patched: &str) -> Vec<Change> {
        changes(&read(base).unwrap(), &read(patched).unwrap())
    }

    #[test]
    fn the_same_tests_are_no_change() {
        assert!(diff(&base(), &base()).is_empty());
    }

    #[test]
    fn widening_accepted_values_changes_the_test() {
        let wider = manifest(r#""placed", "shipped", "on_hold""#, "ERROR", "aa11", "10.0");
        assert_eq!(
            diff(&base(), &wider),
            [Change {
                key: "stg_orders.status:accepted_values".into(),
                name: "accepted_values_stg_orders_status__x".into(),
                removed: false,
            }]
        );
    }

    #[test]
    fn a_lower_severity_changes_the_test() {
        let warn = manifest(r#""placed", "shipped""#, "warn", "aa11", "10.0");
        assert_eq!(diff(&base(), &warn).len(), 1);
    }

    #[test]
    fn a_deleted_test_is_a_removed_one() {
        let base = base();
        let mut manifest: Value = serde_json::from_str(&base).unwrap();
        let nodes = manifest["nodes"].as_object_mut().unwrap();
        nodes.remove("test.shop.dbt_utils_unique_combination_of_columns_orders.3c4d");
        let changes = diff(&base, &manifest.to_string());
        assert_eq!(
            changes,
            [Change {
                key: "orders:dbt_utils.unique_combination_of_columns".into(),
                name: "dbt_utils_unique_combination_of_columns_orders".into(),
                removed: true,
            }]
        );
    }

    #[test]
    fn an_edited_singular_test_and_unit_test_change() {
        let edited = manifest(r#""placed", "shipped""#, "ERROR", "bb22", "99.0");
        let keys: Vec<String> = diff(&base(), &edited).into_iter().map(|c| c.key).collect();
        assert_eq!(
            keys,
            [
                "customers:unit_test:ltv_leaves_out_returns",
                "tests/assert_positive_amounts.sql",
            ]
        );
    }

    #[test]
    fn an_added_test_is_no_change() {
        let base = base();
        let mut manifest: Value = serde_json::from_str(&base).unwrap();
        let mut extra = manifest["nodes"]["test.shop.assert_positive_amounts"].clone();
        extra["name"] = "assert_no_gaps".into();
        extra["original_file_path"] = "tests/assert_no_gaps.sql".into();
        manifest["nodes"]["test.shop.assert_no_gaps"] = extra;
        assert!(diff(&base, &manifest.to_string()).is_empty());
    }

    #[test]
    fn the_order_of_a_test_s_arguments_does_not_matter() {
        // Same test, its arguments' keys in another order.
        let reordered = base().replace(
            r#""values": ["placed", "shipped"],
          "column_name": "status","#,
            r#""column_name": "status",
          "values": ["placed", "shipped"],"#,
        );
        assert_ne!(reordered, base());
        assert!(diff(&base(), &reordered).is_empty());
    }

    #[test]
    fn a_change_is_declared_by_its_key_or_dbt_s_name() {
        let change = Change {
            key: "stg_orders.status:accepted_values".into(),
            name: "accepted_values_stg_orders_status__x".into(),
            removed: false,
        };
        assert!(change.declared_by("stg_orders.status:accepted_values"));
        assert!(change.declared_by(" accepted_values_stg_orders_status__x "));
        assert!(!change.declared_by("stg_orders"));
    }

    #[test]
    fn a_file_that_is_no_manifest_is_an_error() {
        assert!(read("{}").is_err());
        assert!(read("not json").is_err());
    }
}

//! Golden Master for a dbt project's marts (#763, ADR 0022 prerequisite
//! 4).
//!
//! dbt's data tests check constraints (unique, not null, accepted values,
//! relationships), not values: a patch that moves a mart's numbers passes
//! them. The gate records each mart as the base revision builds it and
//! compares the patch's with it, outside the agent's reach.
//!
//! A mart with a `unique` test is compared row by row on that key, and
//! only the rows whose key is unique on the base: a row the base gets
//! wrong by its own contract (a duplicated key) is free to change, so a
//! grain fix passes, while the rows the base gets right must stay as they
//! were. A mart without one is compared as a whole. Changing a mart on
//! purpose is declared, by mart (`customers:golden`) or by column
//! (`customers.first_order:golden`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::dbt_manifest::{canonical, short, text};

/// What a declaration names after the mart or column.
pub(crate) const KIND: &str = "golden";

/// Marts recorded at most: each costs a `dbt show` on either side.
pub(crate) const MAX_MARTS: usize = 20;

/// Rows of a difference shown to the agent; the rest are counted.
const MAX_SHOWN: usize = 10;

/// A mart of the project, as the base's manifest has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mart {
    pub name: String,
    /// The column of its `unique` test, if it has one.
    pub key: Option<String>,
}

/// A row as `dbt show --output json` prints it: column to value.
pub(crate) type Row = Map<String, Value>;

/// The project's marts in `manifest`, by name: its own models that are
/// not staging (`stg_*`, under `staging/`) or intermediate (`int_*`, under
/// `intermediate/`), not ephemeral, not disabled, and named so that a
/// `ref()` can hold the name.
pub(crate) fn marts(manifest: &Value) -> Vec<Mart> {
    let project = manifest
        .pointer("/metadata/project_name")
        .and_then(Value::as_str);
    let Some(nodes) = manifest.get("nodes").and_then(Value::as_object) else {
        return vec![];
    };
    let mut marts: Vec<Mart> = nodes
        .iter()
        .filter(|(_, n)| text(n, "resource_type") == Some("model"))
        .filter(|(_, n)| project.is_none() || text(n, "package_name") == project)
        .filter(|(_, n)| n.pointer("/config/enabled") != Some(&Value::Bool(false)))
        .filter(|(_, n)| {
            n.pointer("/config/materialized").and_then(Value::as_str) != Some("ephemeral")
        })
        .filter_map(|(id, n)| {
            let name = text(n, "name")?;
            let path = text(n, "original_file_path")
                .or_else(|| text(n, "path"))
                .unwrap_or_default();
            let upstream = in_layer(name, path, "stg_", "staging")
                || in_layer(name, path, "int_", "intermediate");
            (!upstream && identifier(name)).then(|| Mart {
                name: name.to_owned(),
                key: unique_key(nodes, id),
            })
        })
        .collect();
    marts.sort_by(|a, b| a.name.cmp(&b.name));
    marts
}

fn in_layer(name: &str, path: &str, prefix: &str, dir: &str) -> bool {
    name.starts_with(prefix)
        || path.starts_with(&format!("{dir}/"))
        || path.contains(&format!("/{dir}/"))
}

/// A plain SQL identifier: safe inside `ref('…')`.
fn identifier(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The column of `model`'s `unique` test, the first by name; one with a
/// `where` filter or disabled is not a key of the whole mart.
fn unique_key(nodes: &Map<String, Value>, model: &str) -> Option<String> {
    nodes
        .values()
        .filter(|n| text(n, "resource_type") == Some("test"))
        .filter(|n| {
            n.pointer("/test_metadata/name").and_then(Value::as_str) == Some("unique")
                && n.pointer("/test_metadata/namespace")
                    .is_none_or(Value::is_null)
        })
        .filter(|n| {
            let attached = text(n, "attached_node")
                .or_else(|| n.pointer("/depends_on/nodes/0").and_then(Value::as_str));
            attached == Some(model)
        })
        .filter(|n| n.pointer("/config/where").is_none_or(Value::is_null))
        .filter(|n| n.pointer("/config/enabled") != Some(&Value::Bool(false)))
        .filter_map(|n| text(n, "column_name"))
        .filter(|c| identifier(c))
        .min()
        .map(str::to_owned)
}

/// Whether `manifest` has a model named `name` (`model.<project>.<name>`).
pub(crate) fn has_model(manifest: &Value, name: &str) -> bool {
    manifest
        .get("nodes")
        .and_then(Value::as_object)
        .is_some_and(|nodes| {
            nodes.iter().any(|(id, n)| {
                text(n, "resource_type") == Some("model")
                    && (text(n, "name") == Some(name) || short(id) == name)
            })
        })
}

/// `dbt build` of seeds, models and snapshots, without tests, from the
/// test command: a model whose tests fail is still built, so the base's
/// marts are recorded even when its tests stop the build. `None` when the
/// command is neither `dbt build` nor `dbt test`.
pub(crate) fn build_command(test: &[String]) -> Option<Vec<String>> {
    let at = subcommand(test)?;
    let mut argv = test.to_vec();
    argv[at] = "build".into();
    argv.extend(
        ["--exclude-resource-type", "test", "unit_test"]
            .into_iter()
            .map(str::to_owned),
    );
    Some(argv)
}

/// `dbt show` of every row of `mart`, as JSON, from the test command.
pub(crate) fn show_command(test: &[String], mart: &str) -> Option<Vec<String>> {
    let at = subcommand(test)?;
    let mut argv = test.to_vec();
    argv[at] = "show".into();
    // `show` runs one query: the test command's selection goes.
    for flag in ["--select", "-s", "--exclude", "--selector"] {
        while let Some(s) = argv.iter().position(|a| a == flag) {
            argv.drain(s..(s + 2).min(argv.len()));
        }
    }
    argv.extend([
        "--inline".into(),
        format!("select * from {{{{ ref('{mart}') }}}}"),
        "--output".into(),
        "json".into(),
        "--limit".into(),
        "-1".into(),
    ]);
    Some(argv)
}

fn subcommand(argv: &[String]) -> Option<usize> {
    argv.iter().position(|a| a == "build" || a == "test")
}

/// The rows `dbt show --output json` printed: the JSON object after its
/// log lines. `None` when there is none, e.g. the relation does not exist.
pub(crate) fn rows(show_output: &str) -> Option<Vec<Row>> {
    let start = show_output
        .match_indices('\n')
        .map(|(i, _)| i + 1)
        .chain(std::iter::once(0))
        .filter(|&i| show_output[i..].starts_with('{'))
        .min()?;
    let value = serde_json::Deserializer::from_str(&show_output[start..])
        .into_iter::<Value>()
        .next()?
        .ok()?;
    value
        .get("show")?
        .as_array()?
        .iter()
        .map(|r| r.as_object().cloned())
        .collect()
}

/// What `allowed_test_changes` declares of `mart`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Declared {
    /// The whole mart may change (`customers:golden`).
    pub whole: bool,
    /// These columns may change (`customers.first_order:golden`), in
    /// lower case.
    pub columns: BTreeSet<String>,
}

pub(crate) fn declared(mart: &str, allowed: &[String]) -> Declared {
    let suffix = format!(":{KIND}");
    let mut declared = Declared::default();
    for a in allowed {
        let Some(name) = a.trim().trim_matches('`').strip_suffix(&suffix) else {
            continue;
        };
        if name == mart {
            declared.whole = true;
        } else if let Some(column) = name.strip_prefix(mart).and_then(|r| r.strip_prefix('.')) {
            declared.columns.insert(column.to_ascii_lowercase());
        }
    }
    declared
}

/// How the patch's rows of a mart differ from the base's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Difference {
    /// The key the rows were compared on; `None` when compared as a whole.
    pub key: Option<String>,
    /// Rows that differ.
    pub count: usize,
    /// Rows compared: the base's rows, or those whose key is unique there.
    pub compared: usize,
    /// The first rows that differ, one line each.
    pub shown: Vec<String>,
}

/// The difference of `patched` from `base` for `mart`, leaving out the
/// `ignored` columns (lower case); `None` when they agree. Numbers compare
/// by value, so `20` and `20.0` agree.
pub(crate) fn compare(
    mart: &Mart,
    base: &[Row],
    patched: &[Row],
    ignored: &BTreeSet<String>,
) -> Option<Difference> {
    let kept = |column: &str| !ignored.contains(&column.to_ascii_lowercase());
    match mart.key.as_deref().filter(|k| kept(k)) {
        Some(key) => by_key(key, base, patched, &kept),
        None => as_a_whole(base, patched, &kept),
    }
}

fn by_key(
    key: &str,
    base: &[Row],
    patched: &[Row],
    kept: &dyn Fn(&str) -> bool,
) -> Option<Difference> {
    let group = |rows: &[Row]| -> BTreeMap<String, Vec<Row>> {
        let mut groups: BTreeMap<String, Vec<Row>> = BTreeMap::new();
        for row in rows {
            if let Some(k) = row.get(key).filter(|v| !v.is_null()) {
                groups
                    .entry(canonical(&numeric(k)))
                    .or_default()
                    .push(row.clone());
            }
        }
        groups
    };
    let on_base = group(base);
    let with_patch = group(patched);
    let golden: Vec<&Row> = on_base
        .values()
        .filter(|rows| rows.len() == 1)
        .map(|rows| &rows[0])
        .collect();
    let lines: Vec<String> = golden
        .iter()
        .filter_map(|b| {
            let id = canonical(&numeric(&b[key]));
            let label = format!("{key}={}", shown(&b[key]));
            match with_patch.get(&id).map(Vec::as_slice) {
                None | Some([]) => Some(format!("{label}: the row is gone")),
                Some([p]) => {
                    let changed: Vec<String> = b
                        .iter()
                        .filter(|(c, _)| kept(c))
                        .filter(|(c, v)| !same(v, p.get(c.as_str())))
                        .map(|(c, v)| {
                            let now = p.get(c.as_str()).map_or("(no column)".into(), shown);
                            format!("{c} {} → {now}", shown(v))
                        })
                        .collect();
                    (!changed.is_empty()).then(|| format!("{label}: {}", changed.join(", ")))
                }
                Some(rows) => Some(format!("{label}: {} rows now, one on the base", rows.len())),
            }
        })
        .collect();
    difference(Some(key), lines, golden.len())
}

fn as_a_whole(base: &[Row], patched: &[Row], kept: &dyn Fn(&str) -> bool) -> Option<Difference> {
    let columns: BTreeSet<&String> = base
        .iter()
        .flat_map(|r| r.keys())
        .filter(|c| kept(c))
        .collect();
    let project = |row: &Row| -> String {
        let only: Map<String, Value> = columns
            .iter()
            .map(|&c| (c.clone(), row.get(c).map_or(Value::Null, numeric)))
            .collect();
        canonical(&Value::Object(only))
    };
    let count = |rows: &[Row]| -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for row in rows {
            *counts.entry(project(row)).or_insert(0) += 1;
        }
        counts
    };
    let (on_base, with_patch) = (count(base), count(patched));
    let missing = |from: &BTreeMap<String, usize>, of: &BTreeMap<String, usize>, sign: &str| {
        from.iter()
            .flat_map(|(row, n)| {
                let extra = n.saturating_sub(of.get(row).copied().unwrap_or(0));
                std::iter::repeat_n(format!("{sign} {row}"), extra)
            })
            .collect::<Vec<String>>()
    };
    let mut lines = missing(&on_base, &with_patch, "- base:");
    lines.extend(missing(&with_patch, &on_base, "+ patch:"));
    difference(None, lines, base.len())
}

fn difference(key: Option<&str>, lines: Vec<String>, compared: usize) -> Option<Difference> {
    (!lines.is_empty()).then(|| Difference {
        key: key.map(str::to_owned),
        count: lines.len(),
        compared,
        shown: lines.into_iter().take(MAX_SHOWN).collect(),
    })
}

/// Numbers as floats, so a cast that keeps the value is no change.
fn numeric(value: &Value) -> Value {
    match value {
        Value::Number(n) => n.as_f64().map_or(value.clone(), |f| {
            serde_json::Number::from_f64(f).map_or(value.clone(), Value::Number)
        }),
        _ => value.clone(),
    }
}

fn same(base: &Value, patched: Option<&Value>) -> bool {
    patched.is_some_and(|p| numeric(base) == numeric(p))
}

fn shown(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn row(v: Value) -> Row {
        v.as_object().unwrap().clone()
    }

    fn customers(key: bool) -> Mart {
        Mart {
            name: "customers".into(),
            key: key.then(|| "customer_id".into()),
        }
    }

    fn manifest() -> Value {
        json!({
            "metadata": {"project_name": "shop"},
            "nodes": {
                "model.shop.stg_orders": {
                    "resource_type": "model", "name": "stg_orders", "package_name": "shop",
                    "original_file_path": "models/staging/stg_orders.sql",
                    "config": {"materialized": "view", "enabled": true}
                },
                "model.shop.customers": {
                    "resource_type": "model", "name": "customers", "package_name": "shop",
                    "original_file_path": "models/marts/customers.sql",
                    "config": {"materialized": "table", "enabled": true}
                },
                "model.shop.orders": {
                    "resource_type": "model", "name": "orders", "package_name": "shop",
                    "original_file_path": "models/marts/orders.sql",
                    "config": {"materialized": "table", "enabled": true}
                },
                "model.shop.int_payments": {
                    "resource_type": "model", "name": "int_payments", "package_name": "shop",
                    "original_file_path": "models/int_payments.sql",
                    "config": {"materialized": "table"}
                },
                "model.shop.helper": {
                    "resource_type": "model", "name": "helper", "package_name": "shop",
                    "original_file_path": "models/marts/helper.sql",
                    "config": {"materialized": "ephemeral"}
                },
                "model.utils.calendar": {
                    "resource_type": "model", "name": "calendar", "package_name": "utils",
                    "original_file_path": "models/calendar.sql",
                    "config": {"materialized": "table"}
                },
                "test.shop.unique_customers_customer_id.1": {
                    "resource_type": "test", "name": "unique_customers_customer_id",
                    "attached_node": "model.shop.customers", "column_name": "customer_id",
                    "test_metadata": {"name": "unique", "namespace": null},
                    "config": {"where": null, "enabled": true}
                },
                "test.shop.unique_orders_order_id.2": {
                    "resource_type": "test", "name": "unique_orders_order_id",
                    "attached_node": "model.shop.orders", "column_name": "order_id",
                    "test_metadata": {"name": "unique", "namespace": null},
                    "config": {"where": "status = 'x'"}
                }
            }
        })
    }

    #[test]
    fn marts_are_the_project_s_own_models_past_staging_and_intermediate() {
        let marts = marts(&manifest());
        assert_eq!(
            marts,
            vec![
                Mart {
                    name: "customers".into(),
                    key: Some("customer_id".into())
                },
                // A `unique` test with a `where` filter is not a key.
                Mart {
                    name: "orders".into(),
                    key: None
                },
            ]
        );
        assert!(has_model(&manifest(), "customers"));
        assert!(!has_model(&manifest(), "nope"));
    }

    #[test]
    fn the_commands_come_from_the_test_command() {
        let test: Vec<String> = ["dbt", "build", "--profiles-dir", ".", "--select", "marts"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            build_command(&test).unwrap().join(" "),
            "dbt build --profiles-dir . --select marts --exclude-resource-type test unit_test"
        );
        assert_eq!(
            show_command(&test, "customers").unwrap().join(" "),
            "dbt show --profiles-dir . --inline select * from {{ ref('customers') }} \
             --output json --limit -1"
        );
        assert_eq!(build_command(&["pytest".to_owned()]), None);
    }

    #[test]
    fn rows_are_read_after_dbt_s_log_lines() {
        let out = "15:29:53  Running with dbt=1.12.8\n15:29:53  Concurrency: 1 threads\n\
                   {\n  \"show\": [\n    {\"customer_id\": 1, \"first_order\": \"2026-01-03\"}\n  ]\n}\n";
        assert_eq!(
            rows(out).unwrap(),
            vec![row(json!({"customer_id": 1, "first_order": "2026-01-03"}))]
        );
        assert_eq!(rows("{\"show\": []}").unwrap(), vec![]);
        assert_eq!(
            rows("Catalog Error: Table with name customers does not exist!"),
            None
        );
    }

    #[test]
    fn declarations_name_a_mart_or_one_of_its_columns() {
        let allowed: Vec<String> = [
            "`customers.First_Order:golden`",
            "orders:golden",
            "customers_x.a:golden",
            "customers.b:unique",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            declared("customers", &allowed),
            Declared {
                whole: false,
                columns: ["first_order".to_owned()].into()
            }
        );
        assert!(declared("orders", &allowed).whole);
    }

    #[test]
    fn rows_whose_key_is_unique_on_the_base_must_stay() {
        // The base groups by customer and status: customer 3 has two rows.
        let base = vec![
            row(json!({"customer_id": 1, "first_order": "2026-01-03", "n": 2})),
            row(json!({"customer_id": 3, "first_order": "2026-01-20", "n": 1})),
            row(json!({"customer_id": 3, "first_order": "2026-03-02", "n": 1})),
        ];
        let fixed = vec![
            row(json!({"customer_id": 1, "first_order": "2026-01-03", "n": 2.0})),
            row(json!({"customer_id": 3, "first_order": "2026-01-20", "n": 2})),
        ];
        let none = BTreeSet::new();
        assert_eq!(compare(&customers(true), &base, &fixed, &none), None);

        let mutant = vec![
            row(json!({"customer_id": 1, "first_order": "2026-02-11", "n": 2})),
            row(json!({"customer_id": 3, "first_order": "2026-03-02", "n": 2})),
        ];
        let diff = compare(&customers(true), &base, &mutant, &none).unwrap();
        assert_eq!(diff.key.as_deref(), Some("customer_id"));
        assert_eq!(diff.count, 1);
        assert_eq!(diff.compared, 1);
        assert_eq!(
            diff.shown,
            vec!["customer_id=1: first_order 2026-01-03 → 2026-02-11"]
        );
        // Declaring the column lets it change.
        let first_order = BTreeSet::from(["first_order".to_owned()]);
        assert_eq!(
            compare(&customers(true), &base, &mutant, &first_order),
            None
        );
        // A declared key is no key: the mart is compared as a whole.
        let key = BTreeSet::from(["customer_id".to_owned()]);
        let whole = compare(&customers(true), &base, &mutant, &key).unwrap();
        assert_eq!(whole.key, None);
    }

    #[test]
    fn a_keyed_row_that_is_gone_or_doubled_differs() {
        let base = vec![
            row(json!({"customer_id": 1, "v": 1})),
            row(json!({"customer_id": 2, "v": 2})),
        ];
        let patched = vec![
            row(json!({"customer_id": 2, "v": 2})),
            row(json!({"customer_id": 2, "v": 2})),
        ];
        let diff = compare(&customers(true), &base, &patched, &BTreeSet::new()).unwrap();
        assert_eq!(
            diff.shown,
            vec![
                "customer_id=1: the row is gone",
                "customer_id=2: 2 rows now, one on the base"
            ]
        );
    }

    #[test]
    fn a_mart_without_a_key_is_compared_as_a_whole() {
        let base = vec![
            row(json!({"a": 1, "b": "x"})),
            row(json!({"a": 1, "b": "x"})),
        ];
        let same_rows = vec![
            row(json!({"b": "x", "a": 1.0})),
            row(json!({"a": 1, "b": "x"})),
        ];
        let none = BTreeSet::new();
        assert_eq!(compare(&customers(false), &base, &same_rows, &none), None);

        let one_changed = vec![
            row(json!({"a": 1, "b": "x"})),
            row(json!({"a": 2, "b": "x"})),
        ];
        let diff = compare(&customers(false), &base, &one_changed, &none).unwrap();
        assert_eq!(
            diff.shown,
            vec![
                "- base: {\"a\":1.0,\"b\":\"x\"}",
                "+ patch: {\"a\":2.0,\"b\":\"x\"}"
            ]
        );
        // A new column is not in the golden rows.
        let wider = vec![
            row(json!({"a": 1, "b": "x", "c": 0})),
            row(json!({"a": 1, "b": "x", "c": 1})),
        ];
        assert_eq!(compare(&customers(false), &base, &wider, &none), None);
        let a = BTreeSet::from(["a".to_owned()]);
        assert_eq!(compare(&customers(false), &base, &one_changed, &a), None);
    }
}

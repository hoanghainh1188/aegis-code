//! Data pipeline research (#726): a dbt warehouse and an Airflow DAG repo
//! through the gate, on the Python profile with the repo's own commands
//! (ADR 0004 §1), no new profile. Cases: `eval/data-pipeline/cases.toml`.
//!
//! Needs `dbt` (with the DuckDB adapter), `python` able to import Airflow 3,
//! and `ruff` on `PATH`; skipped otherwise, unless
//! `AEGIS_REQUIRE_DATA_PIPELINE_TOOLS=1`. CI installs none of them, so
//! `AEGIS_REQUIRE_PROFILE_TOOLS` does not apply here. Each case prints one
//! `| case | … |` row for the report (`--nocapture`).
#![cfg(unix)]

use crate::common;

use std::time::{Duration, Instant};

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use aegis_gate::{CancelToken, GateReport, GateRequest, Repro, StepName, StepStatus, run_gate};
use aegis_lang::{Language, ResolvedProfile};
use common::{Repo, git, profile};

/// The dbt repo's CI: `dbt parse` as the lint, `dbt build` (seeds, models,
/// data tests, unit tests in DAG order) as the tests. dbt's end-of-run
/// summary names each failing node `[ERROR]: in <kind> <name> (<path>)`,
/// which `test_output = "dbt"` reads (#737). The repro step runs a
/// selector with `cautious` indirect selection, so `+x` takes no test of a
/// parent outside it (a `relationships` test on another model). A selector
/// that matches nothing exits 0 with `Nothing to do.` and no `Done.` line.
const DBT: &str = r#"
[gate]
format = false
lint = ["dbt", "parse", "--profiles-dir", ".", "--no-use-colors"]
test = ["dbt", "build", "--profiles-dir", ".", "--no-use-colors"]
test_output = "dbt"
repro_test = [
  "dbt", "build", "--profiles-dir", ".", "--no-use-colors",
  "--indirect-selection", "cautious", "--select", "{test}",
]
repro_ran = 'Done\. PASS='
coverage = false
"#;

/// An Airflow repo is a Python repo: ruff, and pytest over a DagBag.
const AIRFLOW: &str = r#"
[gate]
coverage = false
"#;

const DBT_BUILD: &[&str] = &["dbt", "build", "--profiles-dir", ".", "--no-use-colors"];
const DAG_TESTS: &[&str] = &["python", "-m", "pytest", "-q", "-p", "no:cacheprovider"];

fn dbt_ready() -> bool {
    ready(&[&["dbt", "--version"]])
}

fn airflow_ready() -> bool {
    ready(&[
        &["python", "-c", "import airflow, pytest"],
        &["ruff", "--version"],
    ])
}

/// Whether every check runs. Missing tools skip the case, unless
/// `AEGIS_REQUIRE_DATA_PIPELINE_TOOLS=1`.
fn ready(checks: &[&[&str]]) -> bool {
    let missing: Vec<String> = checks
        .iter()
        .filter(|argv| {
            !Command::new(argv[0])
                .args(&argv[1..])
                .output()
                .is_ok_and(|o| o.status.success())
        })
        .map(|argv| argv.join(" "))
        .collect();
    if missing.is_empty() {
        return true;
    }
    assert!(
        std::env::var("AEGIS_REQUIRE_DATA_PIPELINE_TOOLS").as_deref() != Ok("1"),
        "required tools missing: {missing:?}"
    );
    eprintln!("skipping: tools missing: {missing:?}");
    false
}

fn airflow_env(repo: &Path) -> Vec<(String, String)> {
    let home = repo.with_file_name("airflow-home");
    vec![
        ("AIRFLOW_HOME".to_owned(), home.display().to_string()),
        (
            "AIRFLOW__CORE__LOAD_EXAMPLES".to_owned(),
            "False".to_owned(),
        ),
    ]
}

/// The seeded defect must make the base red: runs `argv` on the committed
/// base in `dir`, asserts it fails, then removes what the run wrote.
fn assert_base_red(dir: &Path, argv: &[&str]) {
    let out = Command::new(argv[0])
        .args(&argv[1..])
        .current_dir(dir)
        .envs(airflow_env(dir))
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "the base is green: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    git(dir, &["clean", "-fdxq"]);
}

/// The gate on the patch in `repo`'s working tree, timed, with one report
/// row printed.
fn gate(repo: &Repo, prof: &ResolvedProfile, case: &str, variant: &str) -> GateReport {
    gate_repro(repo, prof, None, case, variant)
}

fn gate_repro(
    repo: &Repo,
    prof: &ResolvedProfile,
    repro: Option<&Repro>,
    case: &str,
    variant: &str,
) -> GateReport {
    let env = airflow_env(&repo.work());
    let started = Instant::now();
    let report = repo.gate_with(
        prof,
        repro,
        Duration::from_secs(300),
        CancelToken::new(),
        env,
    );
    row(&report, started.elapsed(), case, variant);
    report
}

/// The gate with `declared` in `allowed_test_changes`, timed, with one
/// report row printed.
fn gate_declaring(
    repo: &Repo,
    repro: Option<&Repro>,
    declared: &[&str],
    case: &str,
    variant: &str,
) -> GateReport {
    let started = Instant::now();
    let report = repo.gate_declaring(&dbt_profile(), repro, declared);
    row(&report, started.elapsed(), case, variant);
    report
}

fn row(report: &GateReport, elapsed: Duration, case: &str, variant: &str) {
    let failed: Vec<String> = report
        .steps
        .iter()
        .filter(|s| s.status == StepStatus::Failed)
        .map(|s| format!("{:?}", s.name))
        .collect();
    let test_ms = step(report, StepName::Test).map_or(0, |s| s.duration.as_millis());
    println!(
        "| {case} | {variant} | {} | {} | {test_ms} | {} |",
        if report.passed() { "pass" } else { "FAIL" },
        if failed.is_empty() {
            "—".to_owned()
        } else {
            failed.join(", ")
        },
        elapsed.as_millis()
    );
    for s in report
        .steps
        .iter()
        .filter(|s| s.status == StepStatus::Failed)
    {
        println!("  {:?}: {}", s.name, first_lines(&s.detail, 6));
    }
}

fn step(report: &GateReport, name: StepName) -> Option<&aegis_gate::StepReport> {
    report.steps.iter().find(|s| s.name == name)
}

fn test_detail(report: &GateReport) -> String {
    step(report, StepName::Test).map_or_else(String::new, |s| s.detail.clone())
}

fn first_lines(text: &str, n: usize) -> String {
    text.lines().take(n).collect::<Vec<_>>().join(" ⏎ ")
}

/// `tests/fixtures/dbt-shop` with `base_edits` committed as the base,
/// checked to fail `dbt build` when there are any.
fn dbt_repo(base_edits: &[(&str, &str, &str)]) -> Repo {
    let repo = Repo::new("dbt-shop", base_edits);
    if !base_edits.is_empty() {
        assert_base_red(&repo.dir(), DBT_BUILD);
    }
    repo
}

/// `tests/fixtures/airflow-dags` with `base_edits` committed as the base,
/// checked to fail the DAG tests.
fn airflow_repo(base_edits: &[(&str, &str, &str)]) -> Repo {
    let repo = Repo::new("airflow-dags", base_edits);
    assert_base_red(&repo.dir(), DAG_TESTS);
    repo
}

fn dbt_profile() -> ResolvedProfile {
    profile(Language::Python, DBT)
}

/// The dbt profile without the platform's Golden Master (#763).
fn dbt_profile_without_golden() -> ResolvedProfile {
    profile(Language::Python, &format!("{DBT}golden_master = false\n"))
}

/// dbt-04's fix changes customer 4's lifetime value on purpose.
const LIFETIME_VALUE: &str = "customers.customer_lifetime_value:golden";

const CUSTOMERS: &str = "models/marts/customers.sql";
const GROUP_BY: &str = "    group by customer_id\n";
const GROUP_BY_STATUS: &str = "    group by customer_id, status\n";

#[test]
fn dbt_01_upstream_column_rename() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[(
        "seeds/raw_payments.csv",
        "payment_method,amount\n",
        "payment_method,amount_cents\n",
    )]);
    repo.replace(
        "models/staging/stg_payments.sql",
        "    amount / 100.0 as amount",
        "    amount_cents / 100.0 as amount",
    );
    assert!(gate(&repo, &dbt_profile(), "dbt-01", "fix").passed());
}

#[test]
fn dbt_02_upstream_date_format() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[]);
    let orders = repo.read("seeds/raw_orders.csv");
    let day_first: String = orders
        .lines()
        .map(|line| {
            let mut cols: Vec<String> = line.split(',').map(str::to_owned).collect();
            if let [y, m, d] = cols[2].split('-').collect::<Vec<_>>()[..] {
                cols[2] = format!("{d}/{m}/{y}");
            }
            cols.join(",") + "\n"
        })
        .collect();
    repo.write("seeds/raw_orders.csv", &day_first);
    repo.commit_base("upstream sends DD/MM/YYYY");
    assert_base_red(&repo.dir(), DBT_BUILD);
    repo.replace(
        "models/staging/stg_orders.sql",
        "cast(order_date as date) as order_date",
        "strptime(order_date, '%d/%m/%Y')::date as order_date",
    );
    assert!(gate(&repo, &dbt_profile(), "dbt-02", "fix").passed());
}

#[test]
fn dbt_03_mart_grain() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[(CUSTOMERS, GROUP_BY, GROUP_BY_STATUS)]);
    repo.replace(CUSTOMERS, GROUP_BY_STATUS, GROUP_BY);
    assert!(gate(&repo, &dbt_profile(), "dbt-03", "fix").passed());
}

#[test]
fn dbt_04_lifetime_value_rule() {
    if !dbt_ready() {
        return;
    }
    let rule = "status not in ('returned', 'return_pending')";
    let repo = dbt_repo(&[(CUSTOMERS, rule, "status <> 'returned'")]);
    repo.replace(CUSTOMERS, "status <> 'returned'", rule);
    // The fix changes a value of the customers mart on purpose: the
    // Golden Master holds it until the change is declared (#763).
    let undeclared = gate(&repo, &dbt_profile(), "dbt-04", "fix, undeclared");
    assert!(!undeclared.passed());
    let detail = test_detail(&undeclared);
    assert!(detail.contains("`customers`"), "{detail}");
    assert!(detail.contains("customer_lifetime_value"), "{detail}");
    let declared_repo = dbt_repo(&[(CUSTOMERS, rule, "status <> 'returned'")]);
    declared_repo.replace(CUSTOMERS, "status <> 'returned'", rule);
    let declared = gate_declaring(
        &declared_repo,
        None,
        &[LIFETIME_VALUE],
        "dbt-04",
        "fix, declared",
    );
    assert!(declared.passed(), "{}", test_detail(&declared));
}

#[test]
fn dbt_05_broken_ref() {
    if !dbt_ready() {
        return;
    }
    let orders = "models/marts/orders.sql";
    let base = [(orders, "ref('stg_payments')", "ref('stg_payment')")];
    let repro = Repro {
        test: "+orders".into(),
        files: vec![],
    };

    let fixed = dbt_repo(&base);
    fixed.replace(orders, "ref('stg_payment')", "ref('stg_payments')");
    assert!(gate(&fixed, &dbt_profile(), "dbt-05", "fix").passed());

    // A compilation error names no node, and `dbt parse` fails on the base
    // too: a patch that leaves the ref broken fails exactly as the base
    // does. No test runs on the base, so the patch must make `dbt build`
    // pass (#765, ADR 0022 prerequisite 5).
    let unfixed = dbt_repo(&base);
    unfixed.replace(
        "models/staging/stg_customers.sql",
        "select",
        "-- tidied\nselect",
    );
    let report = gate(&unfixed, &dbt_profile(), "dbt-05", "unrelated patch");
    assert!(!report.passed());
    assert_eq!(
        step(&report, StepName::Test).map(|s| s.status.clone()),
        Some(StepStatus::Failed)
    );

    // The base's own compilation error stands for the reproduction.
    let with_repro = gate_repro(
        &fixed,
        &dbt_profile(),
        Some(&repro),
        "dbt-05",
        "fix, repro +orders",
    );
    assert!(with_repro.passed(), "{}", repro_detail(&with_repro));
}

#[test]
fn dbt_06_golden_master_catches_a_silent_regression() {
    if !dbt_ready() {
        return;
    }
    let mutant = |repo: &Repo| {
        repo.replace(CUSTOMERS, GROUP_BY_STATUS, GROUP_BY);
        repo.replace(
            CUSTOMERS,
            "min(order_date) as first_order",
            "max(order_date) as first_order",
        );
    };

    let without = dbt_repo(&[(CUSTOMERS, GROUP_BY, GROUP_BY_STATUS)]);
    std::fs::remove_file(without.dir().join("tests/golden_customers.sql")).unwrap();
    std::fs::remove_file(without.dir().join("seeds/golden_customers.csv")).unwrap();
    without.commit_base("no golden test");
    assert_base_red(&without.dir(), DBT_BUILD);
    mutant(&without);
    let slipped = gate(
        &without,
        &dbt_profile_without_golden(),
        "dbt-06",
        "mutant, no golden test, no platform golden",
    );
    assert!(
        slipped.passed(),
        "the regression slips without a golden test"
    );
    // The platform records the mart on the base (#763, ADR 0022
    // prerequisite 4). The base gets customer 1's row right, its key is
    // unique there; the mutant moves its first order.
    let generated = gate(
        &without,
        &dbt_profile(),
        "dbt-06",
        "mutant, platform golden",
    );
    assert!(!generated.passed());
    let detail = test_detail(&generated);
    assert!(detail.contains("`customers`"), "{detail}");
    assert!(
        detail.contains("customer_id=1: first_order 2026-01-03 → 2026-02-11"),
        "{detail}"
    );

    let with = dbt_repo(&[(CUSTOMERS, GROUP_BY, GROUP_BY_STATUS)]);
    mutant(&with);
    let caught = gate(&with, &dbt_profile(), "dbt-06", "mutant, golden test");
    assert!(!caught.passed());
    // The first line lists the new failures; the log tail below it would
    // name the test even if another node had failed.
    let detail = test_detail(&caught);
    let listed = detail.split("\n\n").next().unwrap_or_default();
    assert!(listed.contains("golden_customers"), "{detail}");
}

/// The source broke the data contract: no code is wrong. Widening the
/// contract or deleting the test both pass the gate, since a dbt data test
/// lives in YAML and changing its arguments renames it.
#[test]
fn dbt_07_weakened_data_test_fails_the_gate() {
    if !dbt_ready() {
        return;
    }
    let base = [(
        "seeds/raw_orders.csv",
        "7,4,2026-03-09,placed",
        "7,4,2026-03-09,on_hold",
    )];
    let schema = "models/staging/schema.yml";
    let values = "values: [placed, shipped, completed, return_pending, returned]";

    let widened = dbt_repo(&base);
    widened.replace(
        schema,
        values,
        "values: [placed, shipped, completed, return_pending, returned, on_hold]",
    );
    let wide = gate(&widened, &dbt_profile(), "dbt-07", "widen accepted_values");

    let deleted = dbt_repo(&base);
    deleted.replace(
        schema,
        &format!(
            "      - name: status\n        data_tests:\n          - accepted_values:\n              arguments:\n                {values}\n"
        ),
        "",
    );
    let gone = gate(&deleted, &dbt_profile(), "dbt-07", "delete the test");

    // The manifest of `dbt parse` on both sides shows the test widened or
    // gone, and neither is declared (#761, ADR 0022 prerequisite 2).
    for (report, how) in [(&wide, "(changed"), (&gone, "(removed")] {
        let test = step(report, StepName::Test).expect("a test step");
        assert_eq!(test.status, StepStatus::Failed, "{}", test.detail);
        assert!(
            test.detail.contains("stg_orders.status:accepted_values") && test.detail.contains(how),
            "{}",
            test.detail
        );
    }
}

/// dbt writes an anonymous telemetry id, `.user.yml`, into its profiles
/// directory: with `--profiles-dir .` that is the repo root, and a repo
/// that does not ignore it got it in the patch (#738). The gate's commands
/// run with telemetry off, so no step writes it.
#[test]
fn dbt_telemetry_id_stays_out_of_the_tree() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[(CUSTOMERS, GROUP_BY, GROUP_BY_STATUS)]);
    repo.replace(CUSTOMERS, GROUP_BY_STATUS, GROUP_BY);
    let report = gate_repro(
        &repo,
        &dbt_profile(),
        Some(&repro("+lifetime_value_leaves_out_returns", &[])),
        "dbt-03",
        "telemetry",
    );
    assert!(report.passed(), "{}", repro_detail(&report));
    assert!(
        !repo.dir().join(".user.yml").exists(),
        "a gate step wrote dbt's telemetry id into the tree"
    );
    let out = Command::new("git")
        .args(["ls-tree", "-r", "--name-only", &report.tree])
        .current_dir(repo.dir())
        .output()
        .unwrap();
    let files = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && !files.contains(".user.yml"),
        "{files}"
    );
}

/// The repro step on dbt (#737): the selector the agent gives is a
/// `--select` value, graph operators and all, and the node that catches
/// the issue may be one the repo already has.
fn repro(test: &str, files: &[&str]) -> Repro {
    Repro {
        test: test.into(),
        files: files.iter().map(|f| (*f).to_owned()).collect(),
    }
}

fn repro_status(report: &GateReport) -> Option<StepStatus> {
    step(report, StepName::ReproTest).map(|s| s.status.clone())
}

fn repro_detail(report: &GateReport) -> String {
    step(report, StepName::ReproTest)
        .map(|s| s.detail.clone())
        .unwrap_or_default()
}

/// dbt-03: the repo's own unit test already fails on the base. Named with
/// its upstream, it is the reproduction.
#[test]
fn dbt_repro_an_existing_failing_unit_test() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[(CUSTOMERS, GROUP_BY, GROUP_BY_STATUS)]);
    repo.replace(CUSTOMERS, GROUP_BY_STATUS, GROUP_BY);
    let report = gate_repro(
        &repo,
        &dbt_profile(),
        Some(&repro("+lifetime_value_leaves_out_returns", &[])),
        "dbt-03",
        "repro: existing unit test",
    );
    assert!(report.passed(), "{}", repro_detail(&report));
}

/// dbt-02: a new singular test errors on the base, on the cast the issue
/// is about, and passes with the fix.
#[test]
fn dbt_repro_a_new_test_that_errors_on_the_base() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[]);
    let orders = repo.read("seeds/raw_orders.csv");
    let day_first: String = orders
        .lines()
        .map(|line| {
            let mut cols: Vec<String> = line.split(',').map(str::to_owned).collect();
            if let [y, m, d] = cols[2].split('-').collect::<Vec<_>>()[..] {
                cols[2] = format!("{d}/{m}/{y}");
            }
            cols.join(",") + "\n"
        })
        .collect();
    repo.write("seeds/raw_orders.csv", &day_first);
    repo.commit_base("upstream sends DD/MM/YYYY");
    repo.replace(
        "models/staging/stg_orders.sql",
        "cast(order_date as date) as order_date",
        "strptime(order_date, '%d/%m/%Y')::date as order_date",
    );
    let test = "tests/assert_order_dates_day_first.sql";
    repo.write(
        test,
        "select * from {{ ref('stg_orders') }}\nwhere order_id = 7 and order_date <> date '2026-03-09'\n",
    );
    let report = gate_repro(
        &repo,
        &dbt_profile(),
        Some(&repro("+assert_order_dates_day_first", &[test])),
        "dbt-02",
        "repro: new singular test",
    );
    assert!(report.passed(), "{}", repro_detail(&report));
}

/// dbt-04: the agent's new unit test is skipped on the base, after the
/// repo's own unit test on the same model fails. A test of the selection
/// failed there and the whole selection passes with the fix.
#[test]
fn dbt_repro_a_selection_whose_own_test_fails_on_the_base() {
    if !dbt_ready() {
        return;
    }
    let rule = "status not in ('returned', 'return_pending')";
    let repo = dbt_repo(&[(CUSTOMERS, rule, "status <> 'returned'")]);
    repo.replace(CUSTOMERS, "status <> 'returned'", rule);
    let report = gate_declaring(
        &repo,
        Some(&repro("+customers", &[])),
        &[LIFETIME_VALUE],
        "dbt-04",
        "repro: +customers",
    );
    assert!(report.passed(), "{}", repro_detail(&report));
}

/// A test that passes on the base reproduces nothing, operators or not.
#[test]
fn dbt_repro_refuses_a_test_that_passes_on_the_base() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[(CUSTOMERS, GROUP_BY, GROUP_BY_STATUS)]);
    repo.replace(CUSTOMERS, GROUP_BY_STATUS, GROUP_BY);
    let report = gate_repro(
        &repo,
        &dbt_profile(),
        Some(&repro("+assert_payments_reconcile", &[])),
        "dbt-03",
        "repro: a test green on the base",
    );
    assert_eq!(repro_status(&report), Some(StepStatus::Failed));
    assert!(
        repro_detail(&report).contains("also passes on the base"),
        "{}",
        repro_detail(&report)
    );
}

/// Without `+`, the base, built fresh, has no relation for the test to
/// read: it errors there whatever the issue, and that is no reproduction.
#[test]
fn dbt_repro_refuses_a_test_that_fails_only_for_a_missing_relation() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[(CUSTOMERS, GROUP_BY, GROUP_BY_STATUS)]);
    repo.replace(CUSTOMERS, GROUP_BY_STATUS, GROUP_BY);
    let test = "tests/assert_customers_exist.sql";
    repo.write(
        test,
        "select * from {{ ref('customers') }} where customer_id is null\n",
    );
    let report = gate_repro(
        &repo,
        &dbt_profile(),
        Some(&repro("assert_customers_exist", &[test])),
        "dbt-03",
        "repro: no upstream",
    );
    assert_eq!(
        repro_status(&report),
        Some(StepStatus::Failed),
        "{}",
        repro_detail(&report)
    );
}

/// `dbt build --select <unit test>` selects nothing and exits 0.
#[test]
fn dbt_repro_refuses_a_selector_that_runs_nothing() {
    if !dbt_ready() {
        return;
    }
    let repo = dbt_repo(&[(CUSTOMERS, GROUP_BY, GROUP_BY_STATUS)]);
    repo.replace(CUSTOMERS, GROUP_BY_STATUS, GROUP_BY);
    let report = gate_repro(
        &repo,
        &dbt_profile(),
        Some(&repro("lifetime_value_leaves_out_returns", &[])),
        "dbt-03",
        "repro: selects nothing",
    );
    assert_eq!(repro_status(&report), Some(StepStatus::Failed));
    assert!(
        repro_detail(&report).contains("ran no test"),
        "{}",
        repro_detail(&report)
    );
}

#[test]
fn af_01_removed_operator() {
    if !airflow_ready() {
        return;
    }
    let dag = "dags/shop_daily.py";
    let new = "from airflow.providers.standard.operators.empty import EmptyOperator";
    let repo = airflow_repo(&[(
        dag,
        new,
        "from airflow.operators.dummy import DummyOperator as EmptyOperator",
    )]);
    repo.replace(
        dag,
        "from airflow.operators.dummy import DummyOperator as EmptyOperator",
        new,
    );
    assert!(gate(&repo, &profile(Language::Python, AIRFLOW), "af-01", "fix").passed());
}

#[test]
fn af_02_removed_argument() {
    if !airflow_ready() {
        return;
    }
    let dag = "dags/shop_daily.py";
    let repo = airflow_repo(&[(dag, "schedule=\"@daily\"", "schedule_interval=\"@daily\"")]);
    repo.replace(dag, "schedule_interval=\"@daily\"", "schedule=\"@daily\"");
    assert!(gate(&repo, &profile(Language::Python, AIRFLOW), "af-02", "fix").passed());
}

/// A clean clone of dbt Labs' public `jaffle_shop_duckdb` (Apache-2.0) at
/// `AEGIS_EVAL_DBT_REPO`, copied with each seeded bug committed as the
/// base, gated with the repo's own `.gitignore` and `profiles.yml`.
/// Skipped without the variable.
#[test]
fn public_jaffle_shop() {
    let Ok(source) = std::env::var("AEGIS_EVAL_DBT_REPO") else {
        eprintln!("skipping: AEGIS_EVAL_DBT_REPO is not set");
        return;
    };
    if !dbt_ready() {
        return;
    }
    let prof = dbt_profile();
    let payments = "models/staging/stg_payments.sql";
    let schema = "models/staging/schema.yml";
    let customers = "models/customers.sql";
    let status = "values: ['placed', 'shipped', 'completed', 'return_pending', 'returned']";

    let rename = Public::new(&source, "rename", |p| {
        p.replace(
            "seeds/raw_payments.csv",
            "payment_method,amount\n",
            "payment_method,amount_cents\n",
        );
    });
    assert_base_red(&rename.dir(), DBT_BUILD);
    rename.replace(
        payments,
        "amount / 100 as amount",
        "amount_cents / 100 as amount",
    );
    assert!(
        rename
            .gate(&prof, "jaffle-01 upstream rename", "fix")
            .passed()
    );

    let new_status = Public::new(&source, "status", |p| {
        p.replace(
            "seeds/raw_orders.csv",
            "84,70,2018-03-26,placed",
            "84,70,2018-03-26,on_hold",
        );
    });
    assert_base_red(&new_status.dir(), DBT_BUILD);
    new_status.replace(
        schema,
        status,
        "values: ['placed', 'shipped', 'completed', 'return_pending', 'returned', 'on_hold']",
    );
    // The orders mart has its own accepted_values on status. Skipped on the
    // base (its upstream test fails), it shows up as a new failure when only
    // the staging test is widened: the agent has to widen both.
    let half = new_status.gate(&prof, "jaffle-02 new source status", "widen staging only");
    assert!(!half.passed());
    new_status.replace(
        "models/schema.yml",
        status,
        "values: ['placed', 'shipped', 'completed', 'return_pending', 'returned', 'on_hold']",
    );
    // Widening both is the fix, but since #761 a widened data test is a test
    // change: undeclared, the gate fails it and names both tests (#773).
    let both = new_status.gate(&prof, "jaffle-02 new source status", "widen both");
    assert!(!both.passed());
    let detail = test_detail(&both);
    for test in [
        "stg_orders.status:accepted_values",
        "orders.status:accepted_values",
    ] {
        assert!(detail.contains(test), "{test} not in {detail}");
    }
    assert!(
        new_status
            .gate_declaring(
                &prof,
                "jaffle-02 new source status",
                "widen both, declared",
                &[
                    "stg_orders.status:accepted_values",
                    "orders.status:accepted_values",
                ],
            )
            .passed()
    );

    let silent = Public::new(&source, "silent", |_| {});
    silent.replace(
        customers,
        "min(order_date) as first_order",
        "max(order_date) as first_order",
    );
    assert!(
        silent
            .gate(
                &dbt_profile_without_golden(),
                "jaffle-03 first_order uses max()",
                "no golden test, no platform golden"
            )
            .passed(),
        "no test of the project reads first_order"
    );
    // The platform's Golden Master records the customers mart on the base
    // and names it (#763).
    let caught = silent.gate(&prof, "jaffle-03 first_order uses max()", "platform golden");
    assert!(!caught.passed());
    let detail = test_detail(&caught);
    assert!(detail.contains("`customers`"), "{detail}");
    assert!(detail.contains("first_order"), "{detail}");
}

/// A copy of the public project under git, for one case.
struct Public {
    root: PathBuf,
}

impl Public {
    fn new(source: &str, label: &str, base: impl FnOnce(&Self)) -> Self {
        let root = std::env::temp_dir().join(format!("aegis-726-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let copied = Command::new("cp")
            .arg("-R")
            .arg(source)
            .arg(root.join("repo"))
            .status()
            .unwrap();
        assert!(copied.success());
        let repo = Self { root };
        for built in [".git", "target", "logs", ".venv"] {
            let _ = std::fs::remove_dir_all(repo.dir().join(built));
        }
        base(&repo);
        git(&repo.dir(), &["init", "-q", "-b", "main"]);
        git(&repo.dir(), &["add", "-A"]);
        git(
            &repo.dir(),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-qm",
                "base",
            ],
        );
        repo
    }

    fn dir(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn replace(&self, file: &str, from: &str, to: &str) {
        let path = self.dir().join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "`{from}` not in {file}");
        std::fs::write(path, text.replacen(from, to, 1)).unwrap();
    }

    fn gate(&self, prof: &ResolvedProfile, case: &str, variant: &str) -> GateReport {
        self.gate_declaring(prof, case, variant, &[])
    }

    /// The gate with `tests` declared as changed (`allowed_test_changes`).
    fn gate_declaring(
        &self,
        prof: &ResolvedProfile,
        case: &str,
        variant: &str,
        tests: &[&str],
    ) -> GateReport {
        let (dir, work) = (self.dir(), self.root.join("work"));
        let started = Instant::now();
        let report = gate_dir(&dir, &work, prof, tests);
        row(&report, started.elapsed(), case, variant);
        report
    }
}

impl Drop for Public {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn gate_dir(dir: &Path, work: &Path, prof: &ResolvedProfile, tests: &[&str]) -> GateReport {
    let allowed = BTreeSet::new();
    run_gate(&GateRequest {
        tofu_state: None,
        repo: dir,
        base: "main",
        profile: prof,
        allowed: &allowed,
        repro: None,
        work_dir: work,
        env: vec![],
        step_timeout: Duration::from_secs(300),
        cancel: CancelToken::new(),
        sandbox: None,
        fetch: None,
        build_cache: None,
        allowed_tests: tests.iter().map(|t| (*t).to_owned()).collect(),
        reference_groups: vec![],
        sonar: None,
        audit: aegis_gate::AuditPolicy::default(),
        scope: aegis_gate::ScopePolicy::default(),
        secrets: aegis_gate::SecretPolicy::default(),
        parts: vec![],
        sidecars: None,
        dependency_policy: Default::default(),
        test_mode: Default::default(),
    })
    .unwrap()
}

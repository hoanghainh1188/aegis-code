//! A base revision on which no test runs at all (#765, ADR 0022
//! prerequisite 5): a dbt project that does not compile, a pytest suite
//! stopped at collection. Both runs then fail alike, so comparing failing
//! tests sees nothing new; the patch must make the whole test command pass
//! instead.
//!
//! The dbt side runs a shell stand-in for `dbt build` that prints dbt's
//! summary lines, so CI needs no dbt; `data_pipeline_eval` runs real dbt.
#![cfg(unix)]

use crate::common;

use aegis_gate::{GateReport, Repro, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile, tools_available};

/// Prints what `dbt build` prints for the fixture's two models: a
/// compilation error (no node runs, no `Done.` line) while `orders` reads
/// a model that does not exist, or while a new test reads a column only
/// the fix adds; a failing `orders` while it holds `BUG`; otherwise all
/// green.
const FAKE_DBT: &str = r#"#!/bin/sh
compile_error() {
  echo "10:28:01  [ERROR]: Encountered an error:"
  echo "Compilation Error"
  echo "  $1"
  exit 2
}
if grep -q "ref('stg_payment')" models/orders.sql; then
  compile_error "Model 'model.shop.orders' (models/orders.sql) depends on a node named 'stg_payment' which was not found"
fi
if [ -f tests/assert_amount.sql ] && grep -q BUG models/orders.sql; then
  compile_error "Test 'test.shop.assert_amount' (tests/assert_amount.sql) reads column 'amount' which was not found"
fi
if [ "$1" = parse ]; then
  mkdir -p target && echo '{"nodes": {}}' > target/manifest.json
  exit 0
fi
if grep -q BUG models/orders.sql; then
  echo "10:16:58  [ERROR]: in model orders (models/orders.sql)"
  echo "  Binder Error: Referenced column \"BUG\" not found in FROM clause!"
  echo "10:16:59  Done. PASS=1 WARN=0 ERROR=1 SKIP=0 NO-OP=0 REUSED=0 TOTAL=2"
  exit 1
fi
echo "10:16:59  Done. PASS=2 WARN=0 ERROR=0 SKIP=0 NO-OP=0 REUSED=0 TOTAL=2"
"#;

const DBT: &str = r#"
[gate]
format = false
lint = ["sh", "ci/dbt.sh", "parse"]
test = ["sh", "ci/dbt.sh", "build"]
test_output = "dbt"
repro_test = ["sh", "ci/dbt.sh", "build", "{test}"]
repro_ran = 'Done\. PASS='
coverage = false
"#;

const ORDERS: &str = "models/orders.sql";
const FIXED: &str = "select * from {{ ref('stg_payments') }}\n";
const BROKEN_REF: &str = "select * from {{ ref('stg_payment') }}\n";
const WITH_BUG: &str = "select BUG from {{ ref('stg_payments') }}\n";

/// The Python fixture with a dbt project on top, `orders` as given.
fn dbt_repo(orders: &str) -> Repo {
    let repo = Repo::new("python", &[]);
    repo.write("ci/dbt.sh", FAKE_DBT);
    repo.write(ORDERS, orders);
    repo.write("models/customers.sql", "select 1 as customer_id\n");
    repo.commit_base("a dbt project");
    repo
}

fn step(report: &GateReport, name: StepName) -> (StepStatus, String) {
    let s = report
        .steps
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no {name:?} step: {report:#?}"));
    (s.status.clone(), s.detail.clone())
}

fn orders_repro(files: &[&str]) -> Repro {
    Repro {
        test: "+orders".into(),
        files: files.iter().map(|f| (*f).to_owned()).collect(),
    }
}

#[test]
fn a_fix_that_makes_the_project_compile_passes() {
    let repo = dbt_repo(BROKEN_REF);
    repo.write(ORDERS, FIXED);
    let report = repo.gate(&profile(Language::Python, DBT), None);
    assert!(report.passed(), "{report:#?}");
}

#[test]
fn a_patch_that_leaves_the_project_broken_fails_the_test_step() {
    let repo = dbt_repo(BROKEN_REF);
    repo.write(
        "models/customers.sql",
        "-- tidied\nselect 1 as customer_id\n",
    );
    let report = repo.gate(&profile(Language::Python, DBT), None);
    assert!(!report.passed());
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("no test runs on the base revision"),
        "{detail}"
    );
}

#[test]
fn on_a_base_that_does_not_compile_any_failing_node_fails() {
    let repo = dbt_repo(BROKEN_REF);
    repo.write(ORDERS, WITH_BUG);
    let report = repo.gate(&profile(Language::Python, DBT), None);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("must make the whole test command pass"),
        "{detail}"
    );
}

#[test]
fn the_base_s_own_compilation_error_stands_for_the_reproduction() {
    let repo = dbt_repo(BROKEN_REF);
    repo.write(ORDERS, FIXED);
    let report = repo.gate(&profile(Language::Python, DBT), Some(&orders_repro(&[])));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Passed, "{detail}");
    assert!(report.passed(), "{report:#?}");
}

#[test]
fn a_test_that_breaks_the_base_s_build_is_still_refused() {
    // The base builds on its own; only the copied test makes it fail to
    // compile: that is the build around the test, not the issue.
    let repo = dbt_repo(WITH_BUG);
    repo.write(ORDERS, FIXED);
    repo.write(
        "tests/assert_amount.sql",
        "select amount from orders where amount < 0\n",
    );
    let repro = orders_repro(&["tests/assert_amount.sql"]);
    let report = repo.gate(&profile(Language::Python, DBT), Some(&repro));
    let (status, detail) = step(&report, StepName::ReproTest);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(detail.contains("did not run as a failing test"), "{detail}");
}

/// pytest only, no ruff: the base's tests import a name the package lost.
const PYTEST: &str = r#"
[gate]
format = false
lint = ["true"]
test = ["python", "-m", "pytest", "-p", "no:cacheprovider"]
test_output = "pytest"
coverage = false
"#;

fn pytest_ready() -> bool {
    tools_available(&[&["python", "-m", "pytest", "--version"]])
}

fn collection_stopped_repo() -> Repo {
    Repo::new(
        "python",
        &[("cart/__init__.py", "class CartFullError", "class CartFull")],
    )
}

#[test]
fn a_suite_stopped_at_collection_must_run_with_the_patch() {
    if !pytest_ready() {
        return;
    }
    let unrelated = collection_stopped_repo();
    unrelated.replace(
        "cart/__init__.py",
        "MAX_ITEMS = 3",
        "MAX_ITEMS = 3  # items",
    );
    let report = unrelated.gate(&profile(Language::Python, PYTEST), None);
    let (status, detail) = step(&report, StepName::Test);
    assert_eq!(status, StepStatus::Failed, "{detail}");
    assert!(
        detail.contains("no test runs on the base revision"),
        "{detail}"
    );

    let fixed = collection_stopped_repo();
    fixed.replace("cart/__init__.py", "class CartFull", "class CartFullError");
    let report = fixed.gate(&profile(Language::Python, PYTEST), None);
    assert!(report.passed(), "{report:#?}");
}

/// #768: Maven, Gradle and .NET print no failing test for a compile
/// error, so a base that does not build and a patch that leaves it so give
/// "no failing test" and the test step fails already, without comparing
/// with the base. (Go needed the base check; see `go_gate`.)
const BUILD_ONLY: &str = r#"
[gate]
format = false
lint = false
typecheck = false
coverage = false
"#;

/// .NET's tree needs `dotnet restore` first, which the gate's fetch step
/// runs in a job (#303): without it `dotnet test --no-restore` builds
/// nothing and exits 0. Here the test command restores from the local
/// package cache itself.
const DOTNET_BUILD_ONLY: &str = r#"
[gate]
format = false
lint = false
typecheck = false
coverage = false
test = ["sh", "-c", "dotnet restore --locked-mode >/dev/null && dotnet test --no-restore"]
test_output = "dotnet"
"#;

/// A fixture whose base does not build: `(language, fixture, file, line
/// the bug breaks, tool to check, gate)`.
type Unbuilt = (
    Language,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
);

const UNBUILT: [Unbuilt; 3] = [
    (
        Language::Java,
        "java",
        "src/main/java/example/cart/Cart.java",
        "items.size() >= MAX_ITEMS",
        &["mvn", "-v"],
        BUILD_ONLY,
    ),
    (
        Language::Kotlin,
        "kotlin",
        "src/main/kotlin/example/cart/Cart.kt",
        "items.size >= MAX_ITEMS",
        &["gradle", "-v"],
        BUILD_ONLY,
    ),
    (
        Language::CSharp,
        "csharp",
        "src/Cart/Cart.cs",
        "_items.Count >= MaxItems",
        &["dotnet", "--version"],
        DOTNET_BUILD_ONLY,
    ),
];

#[test]
fn a_compile_error_on_both_sides_fails_the_test_step_in_jvm_and_dotnet() {
    for (language, fixture, file, line, tool, gate) in UNBUILT {
        if !tools_available(&[tool]) {
            continue;
        }
        let broken = line
            .replace("MAX_ITEMS", "MAX_ITEM")
            .replace("MaxItems", "MaxItem");
        let repo = Repo::new(fixture, &[(file, line, broken.as_str())]);
        repo.replace(file, &broken, &format!("{broken} /* unrelated */"));
        let report = repo.gate(&profile(language, gate), None);
        let (status, detail) = step(&report, StepName::Test);
        assert_eq!(status, StepStatus::Failed, "{fixture}: {detail}");
        assert!(
            detail.contains("without a failing test"),
            "{fixture}: {detail}"
        );
    }
}

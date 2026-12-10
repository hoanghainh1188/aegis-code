//! "Done when" of #762 (ADR 0022 prerequisite 3): on a dbt repo, a ticket
//! whose base build fails first on a data test of a staging model, with
//! the code building, goes to the diagnosis lane with the failing rows and
//! no PR, whatever Light's triage said (`dbt-07`, a feed's new status). A
//! ticket whose build fails on the code (`dbt-03`, a mart's grain) goes to
//! the fix loop. dbt is a shell stand-in: `build` reads the repo as the
//! real one would fail on it, `parse` writes the manifest's parts the gate
//! reads, `show` previews the failing rows. Every `build` and `show` needs
//! the gate's `profiles.yml` (#776): the repo's own one is never read.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use aegis_lang::Profiles;
use aegis_ledger::{
    IssueId, LedgerEvent, LedgerStore, MemoryLedger, Outcome, PriceTable, TriageCategory,
};
use aegis_lifecycle::{IssueInput, Platform, RunConfig, run_issue};
use aegis_provider::{
    ContentBlock, ModelProvider, ProviderError, Request, Response, StopReason, Usage,
};
use tokio_util::sync::CancellationToken;

use common::{PRICES, Scratch, aci_bin, git, tools_ready};

const FAKE_DBT: &str = r#"#!/bin/sh
set -e
case "$1" in
build|show)
  if ! grep -q '^"default":' "${DBT_PROFILES_DIR:-/nonexistent}/profiles.yml" 2>/dev/null; then
    echo "Runtime Error: not the gate's profile (DBT_PROFILES_DIR=${DBT_PROFILES_DIR:-})"
    exit 3
  fi
  ;;
esac
case "$1" in
parse)
  mkdir -p target
  cat > target/manifest.json <<'JSON'
{"nodes": {
  "model.shop.stg_orders": {"resource_type": "model", "name": "stg_orders",
    "original_file_path": "models/staging/stg_orders.sql"},
  "model.shop.customers": {"resource_type": "model", "name": "customers",
    "original_file_path": "models/marts/customers.sql"},
  "test.shop.accepted_values_stg_orders_status.1a": {"resource_type": "test",
    "name": "accepted_values_stg_orders_status", "attached_node": "model.shop.stg_orders",
    "column_name": "status", "config": {"severity": "ERROR"},
    "test_metadata": {"name": "accepted_values", "namespace": null,
      "kwargs": {"values": ["placed", "shipped"], "column_name": "status"}}},
  "test.shop.unique_customers_customer_id.2b": {"resource_type": "test",
    "name": "unique_customers_customer_id", "attached_node": "model.shop.customers",
    "column_name": "customer_id", "config": {},
    "test_metadata": {"name": "unique", "kwargs": {"column_name": "customer_id"}}}
}}
JSON
  echo "Done."
  ;;
build)
  echo "10:24:01  Running with dbt=1.10.0"
  if grep -q on_hold seeds/raw_orders.csv; then
    echo "10:24:08  [ERROR]: in test accepted_values_stg_orders_status (models/staging/schema.yml)"
    echo "10:24:08    Got 1 result, configured to fail if != 0"
    echo "10:24:08  Done. PASS=5 WARN=0 ERROR=1 SKIP=2 NO-OP=0 TOTAL=8"
    exit 1
  fi
  if grep -q "customer_id, status" models/marts/customers.sql; then
    echo "10:24:08  [ERROR]: in test unique_customers_customer_id (models/marts/schema.yml)"
    echo "10:24:08    Got 2 results, configured to fail if != 0"
    echo "10:24:08  Done. PASS=7 WARN=0 ERROR=1 SKIP=0 NO-OP=0 TOTAL=8"
    exit 1
  fi
  echo "10:24:08  Done. PASS=8 WARN=0 ERROR=0 SKIP=0 NO-OP=0 TOTAL=8"
  ;;
show)
  echo "10:24:12  Running with dbt=1.10.0"
  echo "10:24:12  Previewing node '$3':"
  echo "| value_field | n_records |"
  echo "| ----------- | --------- |"
  echo "| on_hold     |         1 |"
  echo ""
  ;;
*)
  echo "unexpected: $*" >&2
  exit 2
  ;;
esac
"#;

const SCHEMA: &str = "version: 2\nmodels:\n  - name: stg_orders\n    columns:\n      - name: status\n        data_tests:\n          - accepted_values:\n              arguments:\n                values: [placed, shipped]\n";
const CUSTOMERS: &str =
    "select customer_id, count(*) as orders\nfrom {{ ref('stg_orders') }}\ngroup by customer_id\n";

/// A dbt repo at `main`, after `edit` of its files, with the fake dbt
/// next to it.
fn dbt_repo(edit: impl FnOnce(&Path)) -> Scratch {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "aegis-data-contract-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let repo = root.join("clone");
    for dir in ["models/staging", "models/marts", "seeds", "bin"] {
        std::fs::create_dir_all(repo.join(dir)).unwrap();
    }
    let files = [
        ("models/staging/schema.yml", SCHEMA),
        (
            "models/staging/stg_orders.sql",
            "select * from {{ ref('raw_orders') }}\n",
        ),
        ("models/marts/customers.sql", CUSTOMERS),
        (
            "seeds/raw_orders.csv",
            "id,customer_id,status\n1,1,placed\n7,4,shipped\n",
        ),
        (".gitignore", "target/\n"),
    ];
    for (path, text) in files {
        std::fs::write(repo.join(path), text).unwrap();
    }
    std::fs::remove_dir(repo.join("bin")).unwrap();
    edit(&repo);
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "-A"]);
    git(
        &repo,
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
    let dbt = root.join("bin/dbt");
    std::fs::create_dir_all(dbt.parent().unwrap()).unwrap();
    std::fs::write(&dbt, FAKE_DBT).unwrap();
    std::fs::set_permissions(&dbt, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&root, &["init", "-q", "--bare", "fork.git"]);
    Scratch(root)
}

fn config(scratch: &Scratch) -> RunConfig {
    let root = &scratch.0;
    let dbt = root.join("bin/dbt").display().to_string();
    RunConfig::from_toml(&format!(
        r#"
[provider]
kind = "claude_api"
[models.light]
id = "light"
[models.core]
id = "core"
[models.expert]
id = "expert"
[run]
state_dir = "{state}"
pricing = "unused"
aci_bin = "{aci}"
step_timeout_s = 120
sandbox = false
[budget]
max_cost_usd = 4.0
max_model_calls = 3
[repo]
path = "{clone}"
language = "python"
base = "main"
key = "shop"
[repo.overrides]
fetch = false
audit = false
[repo.overrides.gate]
format = false
typecheck = false
coverage = false
lint = ["{dbt}", "parse"]
test = ["{dbt}", "build"]
test_output = "dbt"
repro_test = ["{dbt}", "build", "--select", "{{test}}"]
[repo.fork]
owner = "me"
name = "shop"
api = "http://127.0.0.1:1"
token_env = "UNUSED"
push_to_local = "{fork}"
[identity]
name = "aegis-bot"
email = "aegis-bot@example.invalid"
"#,
        state = root.join("state").display(),
        aci = aci_bin().display(),
        clone = root.join("clone").display(),
        fork = root.join("fork.git").display(),
    ))
    .unwrap()
}

/// Light triages every ticket `code_bug` at 0.6, as in the #735 run, and
/// diagnoses with one finding the ticket shows; Core answers nothing.
#[derive(Default)]
struct Model {
    requests: Mutex<Vec<Request>>,
}

impl Model {
    fn asked(&self, model: &str) -> Vec<Request> {
        let all = self.requests.lock().unwrap();
        all.iter().filter(|r| r.model == model).cloned().collect()
    }
}

impl ModelProvider for Model {
    async fn send(&self, request: &Request) -> Result<Response, ProviderError> {
        self.requests.lock().unwrap().push(request.clone());
        let system = request.system.concat();
        let text = match request.model.as_str() {
            "light" if system.contains("You triage") => {
                r#"{"kind": "bug", "has_repro_info": false, "suspected_crates": [], "summary": "The build fails.", "triage": "code_bug", "triage_confidence": 0.6, "triage_reason": "The build fails on a test."}"#
            }
            "light" if system.contains("You diagnose") => {
                r#"{"findings": [{"text": "The orders feed sends a status the test does not list.", "evidence": [{"location": "ticket:1", "excerpt": "on_hold"}]}],
                    "steps": [{"text": "Ask the order system's owner whether on_hold is a new status.", "evidence": [{"location": "ticket:1", "excerpt": "on_hold"}]}],
                    "questions": []}"#
            }
            "light" => "fix: the build",
            _ => "I could not find the cause.",
        };
        Ok(Response {
            id: "msg".into(),
            model: "scripted".into(),
            content: vec![ContentBlock::text(text)],
            stop_reason: Some(StopReason::EndTurn),
            usage: Usage {
                input_tokens: 100,
                output_tokens: 10,
                ..Usage::default()
            },
        })
    }
}

fn platform(config: RunConfig) -> Arc<Platform<Model, MemoryLedger>> {
    Arc::new(Platform {
        config,
        provider: Model::default(),
        store: MemoryLedger::new(),
        prices: PriceTable::from_toml(PRICES).unwrap(),
        profiles: Profiles::builtin().unwrap(),
        github: aegis_pr::TokenSource::Static("t".into()),
    })
}

fn ticket(title: &str, body: &str) -> IssueInput {
    IssueInput {
        cve: None,
        upgrade: None,
        id: "shop-7".into(),
        title: title.into(),
        body: body.into(),
        url: "https://github.com/me/shop/issues/7".into(),
        base: None,
        hidden: None,
        kind: None,
        source: Some("github".into()),
        memory: String::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_s_new_value_goes_to_diagnosis_with_its_rows() {
    let scratch = dbt_repo(|repo| {
        std::fs::write(
            repo.join("seeds/raw_orders.csv"),
            "id,customer_id,status\n1,1,placed\n7,4,on_hold\n",
        )
        .unwrap();
    });
    let p = platform(config(&scratch));
    let issue = ticket(
        "dbt build fails on the status test of stg_orders",
        "The nightly `dbt build` fails on the `accepted_values` test of `stg_orders.status`: order 7 has status `on_hold`.\nPlease get the nightly build green again.",
    );
    let report = run_issue(Arc::clone(&p), issue, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(report.outcome, Outcome::Diagnosed, "{report:?}");
    assert_eq!(report.pr_url, None);
    let text = report.diagnosis.clone().unwrap();
    assert!(text.starts_with("**Diagnosis**: data_issue"), "{text}");
    assert!(
        text.contains(
            "fails first on the data test `stg_orders.status:accepted_values` of the staging \
             model `stg_orders`"
        ),
        "{text}"
    );
    assert!(
        text.contains("```text\n| value_field | n_records |\n| ----------- | --------- |\n| on_hold | 1 |\n```"),
        "the failing rows: {text}"
    );
    assert!(text.contains("No PR was opened"), "{text}");
    assert!(
        text.contains("1. Ask the order system's owner whether on_hold is a new status."),
        "{text}"
    );
    assert!(p.provider.asked("core").is_empty(), "no fix was tried");
    let diagnose = p
        .provider
        .asked("light")
        .into_iter()
        .find(|r| r.system.concat().contains("You diagnose"))
        .expect("Light diagnosed");
    let prompt = serde_json::to_string(&diagnose.messages).unwrap();
    assert!(prompt.contains("<platform_finding>"), "{prompt}");
    assert!(
        !scratch.0.join("state/jobs/shop-7/repo").exists(),
        "no worktree of the job's"
    );
    let events = p
        .store
        .events(&IssueId::parse("shop-7").unwrap())
        .await
        .unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            LedgerEvent::Diagnosed {
                category: TriageCategory::DataIssue,
                ..
            }
        )),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_fails_on_the_code_goes_to_the_fix_loop() {
    if !tools_ready() {
        return;
    }
    let scratch = dbt_repo(|repo| {
        std::fs::write(
            repo.join("models/marts/customers.sql"),
            CUSTOMERS.replace("group by customer_id", "group by customer_id, status"),
        )
        .unwrap();
    });
    let p = platform(config(&scratch));
    let issue = ticket(
        "customers mart has several rows for the same customer",
        "The `customers` mart returns more than one row for some customers, and `dbt build` fails its tests.",
    );
    let report = run_issue(Arc::clone(&p), issue, CancellationToken::new())
        .await
        .unwrap();
    assert_ne!(report.outcome, Outcome::Diagnosed, "{report:?}");
    assert_eq!(report.diagnosis, None);
    assert!(
        !p.provider.asked("core").is_empty(),
        "the fix loop took it: {report:?}"
    );
}

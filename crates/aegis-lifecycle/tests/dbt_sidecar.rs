//! "Done when" of #776: a dbt repo whose CI target is a PostgreSQL sidecar
//! (`gate.dbt_target = "postgres"`, ADR 0013) builds on that sidecar in
//! the job's other dbt commands too, not only in the gate's (#764). The
//! data-contract check of `dbt-07` (a feed's new status) reports the
//! failing rows from it, and the agent's `run_tests` passes on it. The
//! repo's own `profiles.yml` names a warehouse no container can reach:
//! a command that read it would fail. `tests/fixtures/dbt-shop`, dbt from
//! the `aegis-sandbox-dbt` image. Skips without Docker or the images,
//! unless `AEGIS_REQUIRE_DOCKER=1`:
//!
//! ```sh
//! docker build -t aegis-sandbox-python docker/python
//! docker build -t aegis-sandbox-dbt docker/dbt
//! docker pull postgres:16-alpine
//! cargo test -p aegis-lifecycle --test it -- dbt_sidecar:: --test-threads=1
//! ```
#![cfg(unix)]

use crate::common;

use std::collections::VecDeque;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use aegis_lang::Profiles;
use aegis_ledger::{MemoryLedger, Outcome, PriceTable};
use aegis_lifecycle::{IssueInput, Platform, RunConfig, run_issue};
use aegis_provider::{
    ContentBlock, ModelProvider, ProviderError, Request, Response, StopReason, Usage,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use common::{PRICES, Scratch, aci_bin, git};

const IMAGES: [&str; 2] = ["aegis-sandbox-dbt", "postgres:16-alpine"];

/// The repo's own profile: a warehouse that does not resolve.
const REPO_PROFILE: &str = "shop:\n  target: prod\n  outputs:\n    prod:\n      type: postgres\n      host: warehouse.invalid\n      port: 5432\n      user: analyst\n      dbname: shop\n      schema: analytics\n      threads: 1\n";

fn docker_ready() -> bool {
    let ok = IMAGES.iter().all(|image| {
        Command::new("docker")
            .args(["image", "inspect", image])
            .output()
            .is_ok_and(|o| o.status.success())
    });
    if !ok {
        assert!(
            std::env::var("AEGIS_REQUIRE_DOCKER").as_deref() != Ok("1"),
            "docker or one of {IMAGES:?} is missing"
        );
        eprintln!("skipping: docker or one of {IMAGES:?} is missing");
    }
    ok
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()));
        } else {
            std::fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

/// `dbt-shop` at `main`, after `edit`, with the repo's profile pointing at
/// a warehouse no container reaches.
fn dbt_shop(edit: impl FnOnce(&Path)) -> Scratch {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "aegis-dbt-sidecar-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let repo = root.join("clone");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/dbt-shop");
    copy_dir(&fixture, &repo);
    std::fs::write(repo.join("profiles.yml"), REPO_PROFILE).unwrap();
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
    git(&root, &["init", "-q", "--bare", "fork.git"]);
    Scratch(root)
}

fn config(scratch: &Scratch) -> RunConfig {
    let root = &scratch.0;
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
step_timeout_s = 300
sandbox = true
[budget]
max_cost_usd = 4.0
max_model_calls = 3
[repo]
path = "{clone}"
language = "python"
base = "main"
key = "shop"
[repo.overrides]
image = "aegis-sandbox-dbt"
fetch = false
audit = false
[repo.overrides.gate]
format = false
typecheck = false
coverage = false
lint = ["dbt", "parse", "--no-use-colors"]
test = ["dbt", "build", "--no-use-colors"]
test_output = "dbt"
repro_test = ["dbt", "build", "--no-use-colors", "--indirect-selection", "cautious", "--select", "{{test}}"]
repro_ran = 'Done\. PASS='
dbt_target = "postgres"
[[repo.sidecars]]
name = "postgres"
image = "postgres:16-alpine"
user = "70:70"
env = {{ POSTGRES_DB = "shop", POSTGRES_HOST_AUTH_METHOD = "trust" }}
tmpfs = ["/var/lib/postgresql/data", "/var/run/postgresql"]
ready = ["pg_isready", "-h", "localhost", "-U", "postgres"]
ready_timeout_s = 30
test_env = {{ PGHOST = "postgres", PGPORT = "5432", PGUSER = "postgres", PGDATABASE = "shop" }}
memory_mb = 512
cpus = 1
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

/// Light triages every ticket `code_bug` and diagnoses with one finding;
/// Core plays `core`, one reply per call.
struct Model {
    core: Mutex<VecDeque<Vec<ContentBlock>>>,
    requests: Mutex<Vec<Request>>,
}

impl Model {
    fn new(core: Vec<Vec<ContentBlock>>) -> Self {
        Self {
            core: Mutex::new(core.into()),
            requests: Mutex::new(vec![]),
        }
    }

    fn asked(&self, model: &str) -> Vec<Request> {
        let all = self.requests.lock().unwrap();
        all.iter().filter(|r| r.model == model).cloned().collect()
    }
}

impl ModelProvider for Model {
    async fn send(&self, request: &Request) -> Result<Response, ProviderError> {
        self.requests.lock().unwrap().push(request.clone());
        let system = request.system.concat();
        let text = |t: &str| vec![ContentBlock::text(t)];
        let content = match request.model.as_str() {
            "light" if system.contains("You triage") => text(
                r#"{"kind": "bug", "has_repro_info": false, "suspected_crates": [], "summary": "The build fails.", "triage": "code_bug", "triage_confidence": 0.6, "triage_reason": "The build fails on a test."}"#,
            ),
            "light" if system.contains("You diagnose") => text(
                r#"{"findings": [{"text": "The orders feed sends a status the test does not list.", "evidence": [{"location": "ticket:1", "excerpt": "on_hold"}]}],
                    "steps": [{"text": "Ask the order system's owner whether on_hold is a new status.", "evidence": [{"location": "ticket:1", "excerpt": "on_hold"}]}],
                    "questions": []}"#,
            ),
            "light" => text("fix: the build"),
            _ => self
                .core
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| text("I could not find the cause.")),
        };
        let tool = content
            .iter()
            .any(|b| matches!(b, ContentBlock::ToolUse { .. }));
        Ok(Response {
            id: "msg".into(),
            model: "scripted".into(),
            content,
            stop_reason: Some(match tool {
                true => StopReason::ToolUse,
                false => StopReason::EndTurn,
            }),
            usage: Usage {
                input_tokens: 100,
                output_tokens: 10,
                ..Usage::default()
            },
        })
    }
}

fn platform(config: RunConfig, model: Model) -> Arc<Platform<Model, MemoryLedger>> {
    Arc::new(Platform {
        config,
        provider: model,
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
async fn the_data_contract_check_reads_the_rows_from_the_sidecar() {
    if !docker_ready() {
        return;
    }
    let scratch = dbt_shop(|repo| {
        let orders = repo.join("seeds/raw_orders.csv");
        let text = std::fs::read_to_string(&orders).unwrap();
        let fed = text.replace("7,4,2026-03-09,placed", "7,4,2026-03-09,on_hold");
        assert_ne!(fed, text);
        std::fs::write(&orders, fed).unwrap();
    });
    let p = platform(config(&scratch), Model::new(vec![]));
    let issue = ticket(
        "dbt build fails on the status test of stg_orders",
        "The nightly `dbt build` fails on the `accepted_values` test of `stg_orders.status`: order 7 has status `on_hold`.\nPlease get the nightly build green again.",
    );
    let report = run_issue(Arc::clone(&p), issue, CancellationToken::new())
        .await
        .unwrap();
    let logs = scratch.0.join("state/jobs/shop-7");
    let build = std::fs::read_to_string(logs.join("data-contract-build.log")).unwrap_or_default();
    assert_eq!(report.outcome, Outcome::Diagnosed, "{report:?}\n{build}");
    let text = report.diagnosis.clone().unwrap();
    assert!(
        text.contains("`stg_orders.status:accepted_values`"),
        "{text}"
    );
    assert!(text.contains("on_hold"), "the failing rows: {text}");
    // Built on the sidecar: the gate's PostgreSQL target, not a DuckDB
    // file and not the repo's warehouse.
    assert!(build.contains("Registered adapter: postgres"), "{build}");
    assert!(!build.contains("warehouse.invalid"), "{build}");
    assert!(p.provider.asked("core").is_empty(), "no fix was tried");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_s_run_tests_builds_on_the_sidecar() {
    if !docker_ready() {
        return;
    }
    let scratch = dbt_shop(|_| {});
    let stop = json!({
        "status": "stopped",
        "cause": "The build passes.",
        "evidence": [{"location": "models/staging/stg_orders.sql:1"}],
        "changes": [],
        "repro_test": null,
        "allowed_test_changes": [],
        "stop_reason": "nothing to fix"
    });
    let core = vec![
        vec![ContentBlock::ToolUse {
            id: "t1".into(),
            name: "run_tests".into(),
            // The sidecar is fresh for each run, as for the gate's test
            // steps: the model is built with the seeds it reads.
            input: json!({"test": "+stg_orders"}),
        }],
        vec![ContentBlock::text(stop.to_string())],
    ];
    let p = platform(config(&scratch), Model::new(core));
    let issue = ticket(
        "stg_orders may drop orders",
        "Check that `stg_orders` builds and its tests pass.",
    );
    let _ = run_issue(Arc::clone(&p), issue, CancellationToken::new())
        .await
        .unwrap();
    let asked = p.provider.asked("core");
    let after = asked.get(1).expect("Core was asked after its run_tests");
    let seen = serde_json::to_string(&after.messages).unwrap();
    assert!(seen.contains("PASSED `+stg_orders`"), "{seen}");
    let log = std::fs::read_to_string(
        scratch
            .0
            .join("state/jobs/shop-7/run_tests/run_tests-1.log"),
    )
    .unwrap_or_default();
    assert!(log.contains("Registered adapter: postgres"), "{log}");
}

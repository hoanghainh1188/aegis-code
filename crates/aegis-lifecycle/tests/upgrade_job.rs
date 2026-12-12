//! An upgrade job (#753, ADR 0020) from start to PR: the platform runs the
//! repo's approved recipe, records it, and the gate holds the patch to the
//! build files the recipe wrote while the agent finishes the upgrade. The
//! recipe and the gate's commands are stand-ins: what is tested is the
//! lifecycle, not cargo.

use crate::common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use aegis_lang::Profiles;
use aegis_ledger::{IssueId, LedgerEvent, LedgerStore, MemoryLedger, Outcome, PriceTable};
use aegis_lifecycle::{IssueInput, Platform, RunConfig, UpgradeBump, UpgradeRecipe, run_issue};
use aegis_provider::{
    ContentBlock, ModelProvider, ProviderError, Request, Response, StopReason, Usage,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use common::{PRICES, Scratch, config, fork_refs, github, repo_with_bug};

/// Core follows its script; Light answers anything (commit messages).
struct Scripted {
    core: Mutex<VecDeque<Vec<ContentBlock>>>,
    requests: Mutex<Vec<Request>>,
}

impl ModelProvider for Scripted {
    async fn send(&self, request: &Request) -> Result<Response, ProviderError> {
        self.requests.lock().unwrap().push(request.clone());
        let content = match request.model.as_str() {
            "core" => self
                .core
                .lock()
                .unwrap()
                .pop_front()
                .expect("Core called more than scripted"),
            _ => vec![ContentBlock::text("chore: upgrade left-pad to 2.0.0")],
        };
        let stop = if content
            .iter()
            .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
        {
            StopReason::ToolUse
        } else {
            StopReason::EndTurn
        };
        Ok(Response {
            id: "r".into(),
            model: request.model.clone(),
            content,
            stop_reason: Some(stop),
            usage: Usage {
                input_tokens: 100,
                output_tokens: 10,
                ..Usage::default()
            },
        })
    }
}

const TOOLCHAIN: &str = "[toolchain]\nchannel = \"stable\"\n";

/// A configuration whose recipe `left-pad-2` writes a lockfile prepared
/// beside the clone and a toolchain file (a protected path), and whose test
/// step is `test`; the upgraded lockfile.
fn setup(test: &str) -> (Scratch, RunConfig, String) {
    let scratch = repo_with_bug();
    let clone = scratch.0.join("clone");
    let lock = std::fs::read_to_string(clone.join("Cargo.lock")).unwrap();
    let upgraded = format!("{lock}# upgraded by left-pad-2\n");
    std::fs::write(scratch.0.join("upgraded.lock"), &upgraded).unwrap();

    let mut cfg = config(&scratch, "http://127.0.0.1:1", 20);
    let overrides: toml::Table = toml::from_str(&format!(
        r#"
audit = ["true", "{{lockfile}}"]
[gate]
format = false
lint = false
test = ["sh", "-c", "{test}"]
# The tests never run `src/lib.rs`'s first line (#756).
coverage = ["sh", "-c", "printf 'SF:src/lib.rs\\nDA:1,0\\nend_of_record\\n' > lcov.info"]
[coverage]
format = "lcov"
path = "lcov.info"
"#
    ))
    .unwrap();
    cfg.repo.overrides = overrides;
    cfg.repo.upgrade_recipes = vec![UpgradeRecipe {
        name: "left-pad-2".into(),
        version: "3".into(),
        bumps: vec![],
        command: vec![
            "sh".into(),
            "-c".into(),
            format!(
                "cp {}/upgraded.lock Cargo.lock && printf '{}' > rust-toolchain.toml",
                scratch.0.display(),
                TOOLCHAIN.replace('\n', "\\n")
            ),
        ],
    }];
    (scratch, cfg, upgraded)
}

fn platform(cfg: RunConfig, core: Vec<Vec<ContentBlock>>) -> Arc<Platform<Scripted, MemoryLedger>> {
    Arc::new(Platform {
        config: cfg,
        provider: Scripted {
            core: Mutex::new(core.into()),
            requests: Mutex::new(vec![]),
        },
        store: MemoryLedger::new(),
        prices: PriceTable::from_toml(PRICES).unwrap(),
        profiles: Profiles::builtin().unwrap(),
        github: aegis_pr::TokenSource::Static("t".into()),
    })
}

fn upgrade_issue(recipe: &str) -> IssueInput {
    IssueInput {
        id: "upgrade-left-pad".into(),
        title: "Upgrade left-pad to 2".into(),
        body: "Move to left-pad 2.".into(),
        url: "https://example.com/upgrade".into(),
        base: None,
        hidden: None,
        kind: None,
        cve: None,
        upgrade: Some(recipe.into()),
        source: None,
        memory: String::new(),
    }
}

fn fork_file(scratch: &Scratch, file: &str) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(scratch.0.join("fork.git"))
        .args(["show", &format!("refs/heads/agent/upgrade-left-pad:{file}")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_finishes_an_upgrade_from_the_pre_pass_s_failure() {
    // The upgraded tree "fails" until the code is adapted.
    let (scratch, mut cfg, upgraded) = setup("grep -q adapted src/lib.rs");
    let server = github().await;
    cfg.repo.fork.api = server.uri();
    let adapt = vec![ContentBlock::ToolUse {
        id: "t1".into(),
        name: "edit".into(),
        input: json!({"file": "src/lib.rs", "from": 1, "to": 0, "content": "// adapted to left-pad 2"}),
    }];
    let answer = vec![ContentBlock::text(
        json!({
            "status": "fixed",
            "cause": "left-pad 2 changed its API.",
            "evidence": [{"location": "src/lib.rs:1"}],
            "changes": [{"location": "src/lib.rs:1", "note": "adapted to left-pad 2"}],
            "repro_test": null,
            "allowed_test_changes": [],
            "stop_reason": null
        })
        .to_string(),
    )];
    let p = platform(cfg, vec![adapt, answer]);
    let report = run_issue(
        Arc::clone(&p),
        upgrade_issue("left-pad-2"),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::PrOpened, "{report:?}");
    // The agent was told what ran and what not to touch.
    let first = p
        .provider
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.model == "core")
        .map(|r| format!("{:?}", r.messages[0]))
        .unwrap();
    assert!(
        first.contains("`left-pad-2` 3")
            && first.contains("Do not edit Cargo.lock, rust-toolchain.toml")
            && first.contains("the whole test command must pass")
            && first.contains("refuse a patch that deletes or skips a test"),
        "{first}"
    );
    // The PR names the changed file no test runs; the recipe's build files
    // are not code a test runs (#756).
    let pulls = server.received_requests().await.unwrap();
    let body: serde_json::Value = pulls
        .iter()
        .find(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/pulls"))
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .unwrap();
    let body = body["body"].as_str().unwrap();
    assert!(
        body.contains("> **Changed files no test reaches:**")
            && body.contains("> - `src/lib.rs` — changed lines 1 never ran"),
        "{body}"
    );
    assert!(
        !body.contains("`Cargo.lock` —") && !body.contains("rust-toolchain"),
        "{body}"
    );
    // The recipe's files are on the PR as it wrote them, beside the fix.
    assert_eq!(fork_file(&scratch, "Cargo.lock"), upgraded);
    assert_eq!(fork_file(&scratch, "rust-toolchain.toml"), TOOLCHAIN);
    assert!(fork_file(&scratch, "src/lib.rs").contains("adapted"));
    let id = IssueId::parse("upgrade-left-pad").unwrap();
    let record = p.store.record(&id).unwrap();
    assert_eq!(record.gate_runs.len(), 2);
    assert!(!record.gate_runs[0].passed && record.gate_runs[1].passed);
    // The ledger names the recipe, its version and what it changed.
    let events = p.store.events(&id).await.unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            LedgerEvent::PrePassRan { recipe, version, files }
                if recipe == "left-pad-2"
                    && version == "3"
                    && files.contains(&"Cargo.lock".to_owned())
                    && files.contains(&"rust-toolchain.toml".to_owned())
        )),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recipe_that_is_not_approved_or_fails_stops_the_job() {
    let (scratch, cfg, _) = setup("true");
    let p = platform(cfg.clone(), vec![]);
    let report = run_issue(p, upgrade_issue("not-approved"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(report.outcome, Outcome::StoppedSteps);
    let reason = report.reason.unwrap_or_default();
    assert!(
        reason.contains("no upgrade recipe `not-approved` is approved"),
        "{reason}"
    );

    let mut failing = cfg;
    failing.repo.upgrade_recipes[0].command = vec!["sh".into(), "-c".into(), "exit 3".into()];
    let p = platform(failing, vec![]);
    let report = run_issue(p, upgrade_issue("left-pad-2"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(report.outcome, Outcome::StoppedSteps);
    let reason = report.reason.unwrap_or_default();
    assert!(
        reason.contains("the upgrade recipe `left-pad-2` 3 failed"),
        "{reason}"
    );
    assert_eq!(fork_refs(&scratch), "");
}

/// A crate `pad` in `vendor/pad-<version>`, as `cargo vendor` lays it out.
fn vendor_pad(clone: &std::path::Path, version: &str) {
    let dir = clone.join(format!("vendor/pad-{version}"));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"pad\"\nversion = \"{version}\"\nedition = \"2021\"\n"),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    std::fs::write(
        dir.join(".cargo-checksum.json"),
        r#"{"files":{},"package":null}"#,
    )
    .unwrap();
}

fn commit(clone: &std::path::Path) {
    for args in [
        &["add", "-A"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "pad 1",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(args)
            .status()
            .unwrap();
        assert!(ok.success());
    }
}

/// #754: a recipe of bumps alone. `cargo-major` moves a crate to its next
/// major version in the manifest and the lockfile (from a vendored
/// directory source, so offline), and the gate takes the pre-pass when the
/// code still builds: no model call.
#[tokio::test(flavor = "multi_thread")]
async fn a_cargo_major_bump_writes_the_manifest_and_the_lockfile() {
    let (scratch, mut cfg, _) = setup("true");
    let clone = scratch.0.join("clone");
    vendor_pad(&clone, "1.4.0");
    vendor_pad(&clone, "2.0.0");
    std::fs::create_dir_all(clone.join(".cargo")).unwrap();
    std::fs::write(
        clone.join(".cargo/config.toml"),
        "[source.crates-io]\nreplace-with = \"vendored\"\n\n[source.vendored]\ndirectory = \"vendor\"\n",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(clone.join("Cargo.toml")).unwrap();
    std::fs::write(
        clone.join("Cargo.toml"),
        manifest.replacen("[dependencies]\n", "[dependencies]\npad = \"1.4\"\n", 1),
    )
    .unwrap();
    let locked = std::process::Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(&clone)
        .status()
        .unwrap();
    assert!(locked.success());
    commit(&clone);

    let server = github().await;
    cfg.repo.fork.api = server.uri();
    cfg.repo.upgrade_recipes = vec![UpgradeRecipe {
        name: "pad-2".into(),
        version: "2.0".into(),
        bumps: vec![UpgradeBump::CargoMajor {
            name: "pad".into(),
            to: "2.0".into(),
        }],
        command: vec![],
    }];
    let p = platform(cfg, vec![]);
    let report = run_issue(
        Arc::clone(&p),
        upgrade_issue("pad-2"),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::PrOpened, "{report:?}");
    assert!(
        fork_file(&scratch, "Cargo.toml").contains("pad = \"2.0\""),
        "{}",
        fork_file(&scratch, "Cargo.toml")
    );
    let lock = fork_file(&scratch, "Cargo.lock");
    assert!(
        lock.contains("name = \"pad\"\nversion = \"2.0.0\""),
        "{lock}"
    );
    assert!(!lock.contains("1.4.0"), "{lock}");
    let id = IssueId::parse("upgrade-left-pad").unwrap();
    let events = p.store.events(&id).await.unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            LedgerEvent::PrePassRan { recipe, files, .. }
                if recipe == "pad-2" && files.len() == 2
        )),
        "{events:?}"
    );

    // A crate the manifest does not declare stops the job with the reason.
    let (_scratch, mut cfg, _) = setup("true");
    cfg.repo.upgrade_recipes = vec![UpgradeRecipe {
        name: "pad-2".into(),
        version: "2.0".into(),
        bumps: vec![UpgradeBump::CargoMajor {
            name: "pad".into(),
            to: "2.0".into(),
        }],
        command: vec![],
    }];
    let report = run_issue(
        platform(cfg, vec![]),
        upgrade_issue("pad-2"),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::StoppedSteps);
    let reason = report.reason.unwrap_or_default();
    assert!(
        reason.contains("`pad` is not in [dependencies]"),
        "{reason}"
    );
}

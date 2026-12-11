//! "Xong khi" of #702: a feature delivered as three stacked PRs, `model`,
//! `api` then `ui`, on the Rust fixture. A review round on the first moves
//! the two above onto it, each gated; the first merged by squash moves the
//! second onto `main` (its PR too) without the first's change in its diff;
//! a conflict leaves the part and the one above as they were, and says why
//! on its PR. No model is called; git, the gate and the ledger are real.

use crate::common;

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use aegis_lang::Profiles;
use aegis_ledger::{IssueId, MemoryLedger, Outcome, PriceTable};
use aegis_lifecycle::{
    FeatureDeliveryMode, FeaturePlan, FeatureRestack, IssueInput, PlannedSubJob, Platform,
    StackedPart, run_feature_restack,
};
use aegis_provider::{ModelProvider, ProviderError, Request, Response};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_partial_json, body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use common::{PRICES, Scratch, config, git, repo_with_bug, tools_ready};

/// A restack calls no model.
struct NoModel;

impl ModelProvider for NoModel {
    async fn send(&self, _: &Request) -> Result<Response, ProviderError> {
        panic!("a restack calls no model")
    }
}

fn plan() -> FeaturePlan {
    let sub = |id: &str, title: &str, file: &str| PlannedSubJob {
        id: id.into(),
        title: title.into(),
        scope: vec![file.into()],
        depends_on: vec![],
    };
    FeaturePlan {
        summary: "Carts are documented.".into(),
        criteria: vec![],
        contracts: vec![],
        dependencies: vec![],
        sub_jobs: vec![
            sub("model", "The cart's notes", "NOTES.md"),
            sub("api", "The cart's API", "API.md"),
            sub("ui", "The cart's screens", "UI.md"),
        ],
        delivery: FeatureDeliveryMode::StackedPrs,
    }
}

fn rev_parse(repo: &Path, rev: &str) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", rev])
        .output()
        .unwrap();
    assert!(out.status.success(), "{rev}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn git_out(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Commits `file` with `text` on `branch` of the clone, made from `from`
/// when it is new; its commit.
fn commit(clone: &Path, branch: &str, from: Option<&str>, file: &str, text: &str) -> String {
    match from {
        Some(from) => git(clone, &["checkout", "-q", "-B", branch, from]),
        None => git(clone, &["checkout", "-q", branch]),
    }
    std::fs::write(clone.join(file), text).unwrap();
    git(clone, &["add", file]);
    git(
        clone,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            &format!("{branch}: {file}"),
        ],
    );
    let tip = rev_parse(clone, "HEAD");
    git(clone, &["checkout", "-q", "main"]);
    tip
}

fn push(scratch: &Scratch, from: &str, to: &str) {
    let fork = scratch.0.join("fork.git");
    git(
        &scratch.0.join("clone"),
        &[
            "push",
            "-q",
            "-f",
            fork.to_str().unwrap(),
            &format!("{from}:refs/heads/{to}"),
        ],
    );
}

fn fork_tip(scratch: &Scratch, branch: &str) -> String {
    rev_parse(&scratch.0.join("fork.git"), &format!("refs/heads/{branch}"))
}

/// Files `branch` changes on the fork from `base`.
fn changed(scratch: &Scratch, base: &str, branch: &str) -> String {
    git_out(
        &scratch.0.join("fork.git"),
        &[
            "diff",
            "--name-only",
            &format!("refs/heads/{base}...refs/heads/{branch}"),
        ],
    )
}

/// The three stacked parts on the fork, each adding its own file.
fn stack(scratch: &Scratch) {
    let clone = scratch.0.join("clone");
    push(scratch, "main", "main");
    commit(
        &clone,
        "model",
        Some("main"),
        "NOTES.md",
        "A cart holds three items.\n",
    );
    commit(
        &clone,
        "api",
        Some("model"),
        "API.md",
        "Cart::add refuses a fourth.\n",
    );
    commit(
        &clone,
        "ui",
        Some("api"),
        "UI.md",
        "The cart shows three items.\n",
    );
    push(scratch, "model", "agent/f7-model");
    push(scratch, "api", "agent/f7-api");
    push(scratch, "ui", "agent/f7-ui");
}

fn parts() -> Vec<StackedPart> {
    vec![
        StackedPart {
            sub_job: "api".into(),
            branch: "agent/f7-api".into(),
            pr_url: Some("https://github.com/me/fixture/pull/12".into()),
        },
        StackedPart {
            sub_job: "ui".into(),
            branch: "agent/f7-ui".into(),
            pr_url: Some("https://github.com/me/fixture/pull/13".into()),
        },
    ]
}

fn platform(scratch: &Scratch, server: &MockServer) -> Arc<Platform<NoModel, MemoryLedger>> {
    Arc::new(Platform {
        config: config(scratch, &server.uri(), 20),
        provider: NoModel,
        store: MemoryLedger::new(),
        prices: PriceTable::from_toml(PRICES).unwrap(),
        profiles: Profiles::builtin().unwrap(),
        github: aegis_pr::TokenSource::Static("t".into()),
    })
}

async fn restack(
    p: &Arc<Platform<NoModel, MemoryLedger>>,
    id: &str,
    restack: FeatureRestack,
) -> aegis_lifecycle::IssueReport {
    let issue = IssueInput {
        id: id.into(),
        title: "Document carts".into(),
        body: String::new(),
        url: "https://github.com/me/fixture/issues/7".into(),
        ..IssueInput::default()
    };
    let p = Arc::clone(p);
    tokio::spawn(async move {
        run_feature_restack(p, issue, restack, CancellationToken::new())
            .await
            .unwrap()
    })
    .await
    .unwrap()
}

/// A review round pushes to the first PR: the second and third are moved
/// onto it, gated each, and their diffs hold their own part only.
#[tokio::test(flavor = "multi_thread")]
async fn a_review_round_below_moves_the_parts_above_onto_it() {
    if !tools_ready() {
        return;
    }
    let scratch = repo_with_bug();
    let server = MockServer::start().await;
    stack(&scratch);
    let clone = scratch.0.join("clone");
    let reviewed = commit(
        &clone,
        "model",
        None,
        "NOTES.md",
        "A cart holds three items.\nA fourth is refused.\n",
    );
    push(&scratch, "model", "agent/f7-model");
    let (api_before, ui_before) = (
        fork_tip(&scratch, "agent/f7-api"),
        fork_tip(&scratch, "agent/f7-ui"),
    );

    let p = platform(&scratch, &server);
    let report = restack(
        &p,
        "f7-restack-1",
        FeatureRestack {
            plan: plan(),
            onto: "agent/f7-model".into(),
            merged_head: None,
            parts: parts(),
        },
    )
    .await;
    assert_eq!(report.outcome, Outcome::Integrated, "{report:?}");
    assert!(
        report
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("2 of 2 parts rebased"),
        "{report:?}"
    );

    let (api, ui) = (
        fork_tip(&scratch, "agent/f7-api"),
        fork_tip(&scratch, "agent/f7-ui"),
    );
    assert_ne!((&api, &ui), (&api_before, &ui_before));
    // Each on the new tip below it, its own file the only change.
    let fork = scratch.0.join("fork.git");
    assert_eq!(rev_parse(&fork, &format!("{api}^")), reviewed);
    assert_eq!(rev_parse(&fork, &format!("{ui}^")), api);
    assert_eq!(
        changed(&scratch, "agent/f7-model", "agent/f7-api"),
        "API.md"
    );
    assert_eq!(changed(&scratch, "agent/f7-api", "agent/f7-ui"), "UI.md");
    // The author kept, the platform the committer.
    assert_eq!(
        git_out(&fork, &["log", "-1", "--format=%an|%cn", &api]),
        "t|aegis-bot"
    );

    let record = p
        .store
        .record(&IssueId::parse("f7-restack-1").unwrap())
        .unwrap();
    assert_eq!(record.gate_runs.len(), 2);
    assert!(record.gate_runs.iter().all(|g| g.passed));

    // Run again: every part is on its base already, nothing moves.
    let again = restack(
        &p,
        "f7-restack-2",
        FeatureRestack {
            plan: plan(),
            onto: "agent/f7-model".into(),
            merged_head: None,
            parts: parts(),
        },
    )
    .await;
    assert_eq!(again.outcome, Outcome::Integrated, "{again:?}");
    assert!(again.reason.unwrap_or_default().contains("0 of 2 parts"));
    assert_eq!(fork_tip(&scratch, "agent/f7-api"), api);
}

/// The first PR merged by squash: the second moves onto `main` and its PR
/// with it, without the first's change in its diff; the third onto it.
#[tokio::test(flavor = "multi_thread")]
async fn a_squash_merge_below_moves_the_next_pr_onto_main() {
    if !tools_ready() {
        return;
    }
    let scratch = repo_with_bug();
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/me/fixture/pulls/12"))
        .and(body_partial_json(json!({ "base": "main" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "number": 12 })))
        .expect(1)
        .mount(&server)
        .await;
    stack(&scratch);
    let clone = scratch.0.join("clone");
    let merged_head = fork_tip(&scratch, "agent/f7-model");
    // The squash: the first part's change as one new commit on main.
    commit(
        &clone,
        "main",
        None,
        "NOTES.md",
        "A cart holds three items.\n",
    );
    push(&scratch, "main", "main");

    let p = platform(&scratch, &server);
    let report = restack(
        &p,
        "f7-restack-3",
        FeatureRestack {
            plan: plan(),
            onto: "main".into(),
            merged_head: Some(merged_head.clone()),
            parts: parts(),
        },
    )
    .await;
    assert_eq!(report.outcome, Outcome::Integrated, "{report:?}");
    assert_eq!(changed(&scratch, "main", "agent/f7-api"), "API.md");
    assert_eq!(changed(&scratch, "agent/f7-api", "agent/f7-ui"), "UI.md");
    let api = fork_tip(&scratch, "agent/f7-api");
    assert_eq!(
        rev_parse(&scratch.0.join("fork.git"), &format!("{api}^")),
        fork_tip(&scratch, "main")
    );
}

/// The part below changed the line the second part changes: the second
/// conflicts, nothing is pushed to it or the third, and its PR says why.
#[tokio::test(flavor = "multi_thread")]
async fn a_conflict_leaves_the_part_and_those_above_and_says_why() {
    if !tools_ready() {
        return;
    }
    let scratch = repo_with_bug();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/me/fixture/issues/12/comments"))
        .and(body_string_contains("agent/f7-model"))
        .and(body_string_contains("API.md"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 1, "html_url": "https://github.com/me/fixture/pull/12#issuecomment-1"
        })))
        .expect(1)
        .mount(&server)
        .await;
    stack(&scratch);
    let clone = scratch.0.join("clone");
    // A person's push below writes the second part's file another way.
    commit(
        &clone,
        "model",
        None,
        "API.md",
        "Cart::add accepts any number.\n",
    );
    push(&scratch, "model", "agent/f7-model");
    let (api_before, ui_before) = (
        fork_tip(&scratch, "agent/f7-api"),
        fork_tip(&scratch, "agent/f7-ui"),
    );

    let p = platform(&scratch, &server);
    let report = restack(
        &p,
        "f7-restack-4",
        FeatureRestack {
            plan: plan(),
            onto: "agent/f7-model".into(),
            merged_head: None,
            parts: parts(),
        },
    )
    .await;
    assert_eq!(report.outcome, Outcome::StoppedSteps, "{report:?}");
    let reason = report.reason.unwrap_or_default();
    assert!(reason.contains("part `api`"), "{reason}");
    assert!(reason.contains("conflicts in API.md"), "{reason}");
    assert_eq!(fork_tip(&scratch, "agent/f7-api"), api_before);
    assert_eq!(fork_tip(&scratch, "agent/f7-ui"), ui_before);
    let record = p
        .store
        .record(&IssueId::parse("f7-restack-4").unwrap())
        .unwrap();
    assert!(record.gate_runs.is_empty());
}

/// Two parts whose base cannot follow are left as they were, before any
/// gate or push: a merged part's next PR that cannot be found, and a
/// merged head the part above no longer starts from.
#[tokio::test(flavor = "multi_thread")]
async fn a_part_whose_base_cannot_follow_is_left_as_it_was() {
    if !tools_ready() {
        return;
    }
    let scratch = repo_with_bug();
    let server = MockServer::start().await;
    stack(&scratch);
    let clone = scratch.0.join("clone");
    let merged_head = fork_tip(&scratch, "agent/f7-model");
    commit(
        &clone,
        "main",
        None,
        "NOTES.md",
        "A cart holds three items.\n",
    );
    push(&scratch, "main", "main");
    let (api_before, ui_before) = (
        fork_tip(&scratch, "agent/f7-api"),
        fork_tip(&scratch, "agent/f7-ui"),
    );
    let p = platform(&scratch, &server);

    let mut unknown = parts();
    unknown[0].pr_url = None;
    let report = restack(
        &p,
        "f7-restack-5",
        FeatureRestack {
            plan: plan(),
            onto: "main".into(),
            merged_head: Some(merged_head),
            parts: unknown,
        },
    )
    .await;
    assert_eq!(report.outcome, Outcome::StoppedSteps, "{report:?}");
    assert!(
        report
            .reason
            .unwrap_or_default()
            .contains("its PR cannot be found"),
    );

    // The merged part was rewritten after the part above was made.
    let rewritten = commit(&clone, "model", None, "NOTES.md", "Rewritten.\n");
    let report = restack(
        &p,
        "f7-restack-6",
        FeatureRestack {
            plan: plan(),
            onto: "main".into(),
            merged_head: Some(rewritten),
            parts: parts(),
        },
    )
    .await;
    assert_eq!(report.outcome, Outcome::StoppedSteps, "{report:?}");
    assert!(
        report
            .reason
            .unwrap_or_default()
            .contains("no longer starts from the head of the part below"),
    );
    assert_eq!(fork_tip(&scratch, "agent/f7-api"), api_before);
    assert_eq!(fork_tip(&scratch, "agent/f7-ui"), ui_before);
    for id in ["f7-restack-5", "f7-restack-6"] {
        let record = p.store.record(&IssueId::parse(id).unwrap()).unwrap();
        assert!(record.gate_runs.is_empty(), "{id}");
    }
}

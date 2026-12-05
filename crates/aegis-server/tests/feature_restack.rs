//! #702: a feature delivered as stacked PRs keeps each PR on the part below
//! it. A push to a part's branch queues a restack of the parts above it,
//! onto that branch; the merge of a part's PR queues one onto what its PR
//! targeted, from the merged head. A feature's restacks run one at a time.

use std::time::Duration;

use aegis_ledger::{IssueId, Outcome};
use aegis_server::feature_restack::restack_task;
use aegis_store::testing::test_db;
use aegis_store::{
    AttemptEnd, Job, JobSource, JobStatus, ModeName, NewJob, NewRepo, RepoId, Store,
};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const HOOK_SECRET: &str = "github-secret";

async fn repo(s: &Store) -> RepoId {
    s.create_repo(&NewRepo {
        slug: "shop".into(),
        url: "https://github.com/acme/shop".into(),
        default_branch: "main".into(),
        language: "rust".into(),
        mode: ModeName::POC,
        max_concurrent_jobs: 4,
        config: json!({}),
    })
    .await
    .unwrap()
    .id
}

fn done(outcome: Outcome, pr_url: Option<String>) -> AttemptEnd {
    AttemptEnd::Done {
        outcome,
        reason: None,
        pr_url,
        patch: None,
        diagnosis: None,
    }
}

/// The next queued job, claimed.
async fn claim(s: &Store) -> Option<aegis_store::Claim> {
    s.claim_job("w", Duration::from_secs(60), 10).await.unwrap()
}

/// The plan Core wrote for a three-part feature, each part on the one
/// before.
fn three_part_plan() -> Value {
    json!({
        "summary": "Refunds of a charge.",
        "criteria": [{"given": "a charge", "when": "it is refunded", "then": "the refund never exceeds it"}],
        "contracts": ["fn refund(charge: &Charge, cents: u64) -> Result<Refund>"],
        "dependencies": [],
        "sub_jobs": [
            {"id": "model", "title": "The refund model", "scope": ["src/refund.rs"], "depends_on": []},
            {"id": "api", "title": "The refund endpoint", "scope": ["src/api.rs"], "depends_on": ["model"]},
            {"id": "ui", "title": "The refund button", "scope": ["src/ui.rs"], "depends_on": ["api"]}
        ],
        "delivery": "stacked_prs"
    })
}

/// A feature of `shop` approved as stacked PRs, each part's PR open as
/// `/pull/11`, `/pull/12`, `/pull/13`; its parts, bottom first.
async fn stacked_feature(s: &Store, shop: RepoId) -> Vec<Job> {
    stacked_feature_retried(s, shop, false).await
}

/// [`stacked_feature`], its middle part stopped once and retried when
/// `retried`.
async fn stacked_feature_retried(s: &Store, shop: RepoId, retried: bool) -> Vec<Job> {
    s.create_job(&NewJob {
        repo_id: shop,
        issue_ref: "acme/shop#1".into(),
        ledger_key: IssueId::parse("shop-1").unwrap(),
        source: JobSource::Github,
        priority: None,
        sla_deadline: None,
    })
    .await
    .unwrap();
    let planned = claim(s).await.unwrap();
    let plan = s
        .finish_attempt(&planned.run, "w", &done(Outcome::AwaitingApproval, None))
        .await
        .unwrap();
    s.save_feature_plan(plan.id, &three_part_plan())
        .await
        .unwrap();
    aegis_server::feature_gate::approve(
        s,
        plan.id,
        Some(aegis_store::DeliveryMode::StackedPrs),
        &aegis_store::Actor::system(),
    )
    .await
    .unwrap();
    for n in 11..=13 {
        let mut part = claim(s).await.expect("the next part");
        if retried && n == 12 {
            let stopped = s
                .finish_attempt(
                    &part.run,
                    "w",
                    &AttemptEnd::Failed {
                        error: "the worker died".into(),
                    },
                )
                .await
                .unwrap();
            s.retry_job(stopped.id).await.unwrap();
            part = claim(s).await.expect("the retry");
        }
        let pr = format!("https://github.com/acme/shop/pull/{n}");
        s.finish_attempt(&part.run, "w", &done(Outcome::PrOpened, Some(pr)))
            .await
            .unwrap();
    }
    s.sub_jobs(plan.id).await.unwrap()
}

fn hooks(s: &Store) -> Router {
    use aegis_server::webhook::{DEFAULT_MAX_BODY_BYTES, GITHUB_SECRET_ENV, WebhookConfig};
    let secrets = aegis_secrets::Secrets::fixed([(GITHUB_SECRET_ENV, HOOK_SECRET)]);
    aegis_server::webhook::router(
        s.clone(),
        WebhookConfig {
            notifier: None,
            secrets,
            label: "aegis".into(),
            burst: 100,
            per_minute: 600,
            gitlab_notifier: None,
            bitbucket_notifier: None,
            bitbucket_dc_notifier: None,
            azure_devops_notifier: None,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            modes: None,
            app: None,
        },
    )
}

/// GitHub delivers `body` as `event`; the answer's `data`.
async fn deliver(app: &Router, event: &str, delivery: &str, body: &Value) -> (StatusCode, Value) {
    use hmac::{Hmac, KeyInit, Mac};
    let body = body.to_string();
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(HOOK_SECRET.as_bytes()).unwrap();
    mac.update(body.as_bytes());
    let hex: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let request = Request::builder()
        .method("POST")
        .uri("/github")
        .header("x-github-event", event)
        .header("x-github-delivery", delivery)
        .header("x-hub-signature-256", format!("sha256={hex}"))
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let answer: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, answer["data"].clone())
}

fn branch(part: &Job) -> String {
    format!("agent/{}", part.ledger_key.as_str().to_ascii_lowercase())
}

fn repository() -> Value {
    json!({ "full_name": "acme/shop", "html_url": "https://github.com/acme/shop" })
}

fn pushed(part: &Job) -> Value {
    json!({
        "ref": format!("refs/heads/{}", branch(part)),
        "after": "1".repeat(40),
        "repository": repository()
    })
}

fn merged(n: u64, part: &Job, head: &str) -> Value {
    json!({
        "action": "closed",
        "pull_request": {
            "number": n,
            "html_url": format!("https://github.com/acme/shop/pull/{n}"),
            "state": "closed",
            "merged": true,
            "head": { "ref": branch(part), "sha": head }
        },
        "repository": repository()
    })
}

/// The restacks of `shop`, oldest first.
async fn restacks(s: &Store, shop: RepoId) -> Vec<Job> {
    let mut jobs: Vec<Job> = s
        .list_jobs(
            &aegis_store::JobFilter {
                repo_id: Some(shop),
                status: None,
            },
            aegis_store::Page::first(50),
        )
        .await
        .unwrap()
        .items
        .into_iter()
        .filter(|j| j.repo_id == shop && j.source == JobSource::Restack)
        .collect();
    jobs.sort_by_key(|j| j.id.0);
    jobs
}

fn parts(task: &aegis_lifecycle::FeatureRestack) -> Vec<(&str, &str, Option<&str>)> {
    task.parts
        .iter()
        .map(|p| (p.sub_job.as_str(), p.branch.as_str(), p.pr_url.as_deref()))
        .collect()
}

#[tokio::test]
async fn a_push_to_a_part_moves_the_parts_above_it_onto_its_branch() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let shop = repo(s).await;
    let stack = stacked_feature(s, shop).await;
    let app = hooks(s);

    // A review round or a person pushed to the bottom part.
    let (status, body) = deliver(&app, "push", "d-1", &pushed(&stack[0])).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["status"], "restack_queued", "{body}");
    let queued = restacks(s, shop).await;
    assert_eq!(queued.len(), 1);
    let task = restack_task(s, &queued[0], "main").await.unwrap().unwrap();
    assert_eq!(task.onto, branch(&stack[0]));
    assert_eq!(task.merged_head, None);
    assert_eq!(
        parts(&task),
        vec![
            (
                "api",
                branch(&stack[1]).as_str(),
                Some("https://github.com/acme/shop/pull/12")
            ),
            (
                "ui",
                branch(&stack[2]).as_str(),
                Some("https://github.com/acme/shop/pull/13")
            ),
        ]
    );
    // The same restack, still queued, is not queued twice.
    let (status, body) = deliver(&app, "push", "d-2", &pushed(&stack[0])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(restacks(s, shop).await.len(), 1);

    // Nothing goes on the top part; a push to a branch of no feature, or
    // one that deleted the branch, moves nothing.
    let (status, _) = deliver(&app, "push", "d-3", &pushed(&stack[2])).await;
    assert_eq!(status, StatusCode::OK);
    let mut gone = pushed(&stack[0]);
    gone["after"] = json!("0".repeat(40));
    let (status, _) = deliver(&app, "push", "d-4", &gone).await;
    assert_eq!(status, StatusCode::OK);
    let mut stray = pushed(&stack[0]);
    stray["ref"] = json!("refs/heads/agent/shop-99");
    let (status, _) = deliver(&app, "push", "d-5", &stray).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(restacks(s, shop).await.len(), 1);

    // While one runs, the next restack of the feature waits for it.
    let running = claim(s).await.unwrap();
    assert_eq!(running.job.id, queued[0].id);
    let (status, _) = deliver(&app, "push", "d-6", &pushed(&stack[1])).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(
        claim(s).await.is_none(),
        "one restack of a feature at a time"
    );
    s.finish_attempt(&running.run, "w", &done(Outcome::Integrated, None))
        .await
        .unwrap();
    let next = claim(s).await.unwrap();
    assert_eq!(next.job.source, JobSource::Restack);
    let task = restack_task(s, &next.job, "main").await.unwrap().unwrap();
    assert_eq!(task.onto, branch(&stack[1]));
    assert_eq!(parts(&task).len(), 1);
    assert_eq!(next.job.status, JobStatus::Running);

    db.drop().await;
}

#[tokio::test]
async fn a_merged_part_moves_the_parts_above_it_onto_what_its_pr_targeted() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let shop = repo(s).await;
    let stack = stacked_feature(s, shop).await;
    let app = hooks(s);

    // PR 1 squash-merged into main from its head.
    let head = "ab".repeat(20);
    let (status, body) = deliver(&app, "pull_request", "m-1", &merged(11, &stack[0], &head)).await;
    assert!(status.is_success(), "{status} {body}");
    let queued = restacks(s, shop).await;
    assert_eq!(queued.len(), 1);
    let task = restack_task(s, &queued[0], "main").await.unwrap().unwrap();
    assert_eq!(task.onto, "main");
    assert_eq!(task.merged_head.as_deref(), Some(head.as_str()));
    assert_eq!(
        parts(&task).iter().map(|p| p.0).collect::<Vec<_>>(),
        ["api", "ui"]
    );
    let first = claim(s).await.unwrap();
    s.finish_attempt(&first.run, "w", &done(Outcome::Integrated, None))
        .await
        .unwrap();

    // Then PR 2: the part under it is merged too, so PR 3 goes on main.
    let head = "cd".repeat(20);
    let (status, body) = deliver(&app, "pull_request", "m-2", &merged(12, &stack[1], &head)).await;
    assert!(status.is_success(), "{status} {body}");
    let queued = restacks(s, shop).await;
    assert_eq!(queued.len(), 2);
    let task = restack_task(s, &queued[1], "main").await.unwrap().unwrap();
    assert_eq!(task.onto, "main");
    assert_eq!(parts(&task).iter().map(|p| p.0).collect::<Vec<_>>(), ["ui"]);

    db.drop().await;
}

#[tokio::test]
async fn a_middle_part_merged_into_the_part_below_moves_the_rest_onto_that_part() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let shop = repo(s).await;
    let stack = stacked_feature(s, shop).await;
    let app = hooks(s);

    // PR 2 merged into PR 1's branch, which is still open.
    let head = "ef".repeat(20);
    let (status, _) = deliver(&app, "pull_request", "m-1", &merged(12, &stack[1], &head)).await;
    assert!(status.is_success());
    let queued = restacks(s, shop).await;
    let task = restack_task(s, &queued[0], "main").await.unwrap().unwrap();
    assert_eq!(task.onto, branch(&stack[0]));
    assert_eq!(parts(&task).iter().map(|p| p.0).collect::<Vec<_>>(), ["ui"]);
    let first = claim(s).await.unwrap();
    s.finish_attempt(&first.run, "w", &done(Outcome::Integrated, None))
        .await
        .unwrap();

    // The same merge delivered again moves nothing.
    let (status, _) = deliver(&app, "pull_request", "m-2", &merged(12, &stack[1], &head)).await;
    assert!(status.is_success());
    assert_eq!(restacks(s, shop).await.len(), 1);

    // The merge moved PR 1's branch: the merged part is passed over.
    let (status, _) = deliver(&app, "push", "p-1", &pushed(&stack[0])).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let queued = restacks(s, shop).await;
    let task = restack_task(s, &queued[1], "main").await.unwrap().unwrap();
    assert_eq!(task.onto, branch(&stack[0]));
    assert_eq!(parts(&task).iter().map(|p| p.0).collect::<Vec<_>>(), ["ui"]);

    db.drop().await;
}

#[tokio::test]
async fn a_retried_part_is_moved_as_its_retry() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let shop = repo(s).await;
    stacked_feature_retried(s, shop, true).await;
    let bottom = s
        .list_jobs(
            &aegis_store::JobFilter {
                repo_id: Some(shop),
                status: None,
            },
            aegis_store::Page::first(50),
        )
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|j| j.pr_url.as_deref() == Some("https://github.com/acme/shop/pull/11"))
        .unwrap();
    let app = hooks(s);

    let (status, body) = deliver(&app, "push", "d-1", &pushed(&bottom)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let queued = restacks(s, shop).await;
    let task = restack_task(s, &queued[0], "main").await.unwrap().unwrap();
    assert_eq!(
        parts(&task).iter().map(|p| p.2).collect::<Vec<_>>(),
        [
            Some("https://github.com/acme/shop/pull/12"),
            Some("https://github.com/acme/shop/pull/13")
        ]
    );

    db.drop().await;
}

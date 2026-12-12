//! #757: an upgrade campaign rolls the library `shared-money` 1 -> 2.0 out
//! to the three services of `eval/upgrade/` (cart, invoice, refund): the
//! library's PR first; once it is merged (its forge says so) and a person
//! says it is published, one `upgrade` job per service, each its own PR,
//! under the campaign's budget. One failing stops none of the others, and
//! aegis never merges or publishes.

use crate::common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_ledger::Outcome;
use aegis_lifecycle::{ModeConfig, Modes};
use aegis_secrets::Secrets;
use aegis_server::api::router_with;
use aegis_server::web::RepoAdmin;
use aegis_store::testing::test_db;
use aegis_store::{AttemptEnd, JobId, JobSource, ModeName, NewRepo, RepoId, RepoRole, Store};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const POC: &str = include_str!("../../../config/poc.toml");
const HOOK_SECRET: &str = "github-secret";

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch() -> Scratch {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!("aegis-campaign-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

fn modes(state_dir: &Path) -> Modes {
    let mut cfg = ModeConfig::from_toml(POC).unwrap();
    cfg.run.state_dir = state_dir.join("state");
    Modes::new(Some(cfg), None).unwrap()
}

/// A repo of `acme`, with `recipe` approved when given.
async fn repo(s: &Store, slug: &str, recipe: Option<&str>) -> RepoId {
    let recipes = recipe.map_or_else(Vec::new, |name| {
        vec![json!({
            "name": name,
            "version": "2.0",
            "bumps": [{ "kind": "cargo-major", "name": "shared-money", "to": "2.0" }],
        })]
    });
    s.create_repo(&NewRepo {
        slug: slug.into(),
        url: format!("https://github.com/acme/{slug}"),
        default_branch: "main".into(),
        language: "rust".into(),
        mode: ModeName::POC,
        max_concurrent_jobs: 1,
        config: json!({
            "sonar": null,
            "fork": { "owner": "acme", "name": slug, "token_env": "AEGIS_TEST_FORK_TOKEN" },
            "upgrade_recipes": recipes,
        }),
    })
    .await
    .unwrap()
    .id
}

async fn api(
    app: &Router,
    token: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn hooks(s: &Store) -> Router {
    use aegis_server::webhook::{DEFAULT_MAX_BODY_BYTES, GITHUB_SECRET_ENV, WebhookConfig};
    let secrets = Secrets::fixed([(GITHUB_SECRET_ENV, HOOK_SECRET)]);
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

/// GitHub says the PR `n` of `slug`, from `branch`, was merged.
async fn merged(app: &Router, slug: &str, n: u64, branch: &str) -> StatusCode {
    use hmac::{Hmac, KeyInit, Mac};
    let body = json!({
        "action": "closed",
        "pull_request": {
            "number": n,
            "html_url": format!("https://github.com/acme/{slug}/pull/{n}"),
            "state": "closed",
            "merged": true,
            "head": { "ref": branch, "sha": "a".repeat(40) }
        },
        "repository": {
            "full_name": format!("acme/{slug}"),
            "html_url": format!("https://github.com/acme/{slug}")
        }
    })
    .to_string();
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
        .header("x-github-event", "pull_request")
        .header("x-github-delivery", format!("merged-{slug}-{n}"))
        .header("x-hub-signature-256", format!("sha256={hex}"))
        .body(Body::from(body))
        .unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

/// Claims the queued job `id` and ends it as `end`.
async fn run(s: &Store, id: JobId, end: AttemptEnd) {
    let claim = s
        .claim_job("w", Duration::from_secs(60), 10)
        .await
        .unwrap()
        .expect("a queued job");
    assert_eq!(claim.job.id, id, "the job claimed");
    s.finish_attempt(&claim.run, "w", &end).await.unwrap();
}

fn pr(slug: &str, n: u64) -> AttemptEnd {
    AttemptEnd::Done {
        outcome: Outcome::PrOpened,
        reason: None,
        pr_url: Some(format!("https://github.com/acme/{slug}/pull/{n}")),
        patch: None,
        diagnosis: None,
    }
}

fn job_id(v: &Value) -> JobId {
    JobId(v["id"].as_i64().expect("a job id"))
}

#[tokio::test]
async fn shared_money_rolls_out_as_one_library_pr_then_three_consumer_prs() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let tmp = scratch();
    let library = repo(s, "shared-money", Some("shared-money-release")).await;
    let cart = repo(s, "svc-cart", Some("shared-money-2")).await;
    let invoice = repo(s, "svc-invoice", Some("shared-money-2")).await;
    let refund = repo(s, "svc-refund", Some("shared-money-2")).await;
    let unrelated = repo(s, "svc-ledger", None).await;

    let admin = RepoAdmin::new(modes(&tmp.0), Secrets::none());
    let app = router_with(s.clone(), common::auth(s), Some(admin));
    let token = common::token(s, "mai").await;
    for r in [library, cart, invoice, refund, unrelated] {
        common::grant(s, "mai", r, RepoRole::Maintainer).await;
    }
    let request = |consumers: Vec<RepoId>, budget: f64| {
        json!({
            "name": "shared-money 2.0",
            "library_repo": library.0,
            "library_recipe": "shared-money-release",
            "library": "shared-money",
            "from_version": "1",
            "to_version": "2.0",
            "recipe": "shared-money-2",
            "consumers": consumers.iter().map(|r| r.0).collect::<Vec<_>>(),
            "budget_usd": budget,
        })
    };
    let consumers = vec![cart, invoice, refund];

    // A ceiling under four jobs at their $4 cap, and a repo that did not
    // approve the recipe, are refused; nothing is queued.
    let (status, body) = api(
        &app,
        &token,
        "POST",
        "/api/v1/campaigns",
        Some(request(consumers.clone(), 15.0)),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("does not cover 4 jobs"), "{body}");
    let (status, body) = api(
        &app,
        &token,
        "POST",
        "/api/v1/campaigns",
        Some(request(vec![cart, unrelated], 16.0)),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("svc-ledger"), "{body}");

    // A maintainer of only some of the repos cannot make it.
    let other = common::token(s, "other").await;
    common::grant(s, "other", library, RepoRole::Maintainer).await;
    let (status, _) = api(
        &app,
        &other,
        "POST",
        "/api/v1/campaigns",
        Some(request(consumers.clone(), 16.0)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 1. The campaign: the library's own upgrade job is queued.
    let (status, made) = api(
        &app,
        &token,
        "POST",
        "/api/v1/campaigns",
        Some(request(consumers.clone(), 16.0)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let c = &made["data"];
    let id = c["id"].as_i64().unwrap();
    assert_eq!(c["state"], "library");
    assert_eq!(c["consumers"].as_array().unwrap().len(), 3);
    assert!(
        c["consumers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["job"].is_null())
    );
    let lib_job = job_id(&c["library_job"]);
    let lib = s.job(lib_job).await.unwrap().unwrap();
    assert_eq!(lib.repo_id, library);
    assert_eq!(lib.source, JobSource::Upgrade);
    assert_eq!(
        lib.issue_ref,
        "upgrade:shared-money-release shared-money 1 2.0"
    );

    // Nothing fans out before the library's PR is open.
    let publish = format!("/api/v1/campaigns/{id}/publish");
    let (status, body) = api(&app, &token, "POST", &publish, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // 2. The library's PR opens, and a person merges it: the forge says so.
    run(s, lib_job, pr("shared-money", 1)).await;
    let branch = format!("agent/{}", lib.ledger_key.as_str().to_ascii_lowercase());
    let hook = hooks(s);
    let status = merged(&hook, "shared-money", 1, &branch).await;
    assert!(status.is_success(), "{status}");
    let (_, shown) = api(
        &app,
        &token,
        "GET",
        &format!("/api/v1/campaigns/{id}"),
        None,
    )
    .await;
    assert_eq!(shown["data"]["state"], "library_merged", "{shown}");
    assert!(shown["data"]["library_merged_at"].is_string(), "{shown}");

    // 3. A person says it is published: one upgrade job per service.
    let (status, done) = api(&app, &token, "POST", &publish, None).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    let c = &done["data"];
    assert_eq!(c["state"], "fanned_out");
    assert_eq!(c["published_by"], "mai");
    let jobs: Vec<JobId> = c["consumers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| job_id(&x["job"]))
        .collect();
    assert_eq!(jobs.len(), 3);
    for (job, repo) in jobs.iter().zip(&consumers) {
        let j = s.job(*job).await.unwrap().unwrap();
        assert_eq!(j.repo_id, *repo);
        assert_eq!(j.source, JobSource::Upgrade);
        assert_eq!(
            j.issue_ref,
            format!("upgrade:shared-money-2 shared-money 1 2.0 campaign-{id}")
        );
    }
    // Only once.
    let (status, _) = api(&app, &token, "POST", &publish, None).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // The cart's job fails; the invoice and refund ones open their PRs.
    run(
        s,
        jobs[0],
        AttemptEnd::Failed {
            error: "the gate failed".into(),
        },
    )
    .await;
    run(s, jobs[1], pr("svc-invoice", 7)).await;
    run(s, jobs[2], pr("svc-refund", 9)).await;
    let (_, shown) = api(
        &app,
        &token,
        "GET",
        &format!("/api/v1/campaigns/{id}"),
        None,
    )
    .await;
    let c = &shown["data"];
    let consumers_shown = c["consumers"].as_array().unwrap();
    assert_eq!(consumers_shown[0]["repo"], "svc-cart");
    assert_eq!(consumers_shown[0]["job"]["status"], "failed", "{shown}");
    assert_eq!(
        consumers_shown[1]["job"]["pr_url"],
        "https://github.com/acme/svc-invoice/pull/7"
    );
    assert_eq!(
        consumers_shown[2]["job"]["pr_url"],
        "https://github.com/acme/svc-refund/pull/9"
    );
    assert!(
        c["spent_usd"].as_f64().unwrap() <= c["budget_usd"].as_f64().unwrap(),
        "{shown}"
    );

    // A viewer of the library repo sees it in the list; others do not.
    let viewer = common::token(s, "viewer").await;
    common::grant(s, "viewer", library, RepoRole::Viewer).await;
    let (_, listed) = api(&app, &viewer, "GET", "/api/v1/campaigns", None).await;
    assert_eq!(listed["data"].as_array().unwrap().len(), 1, "{listed}");
    let stranger = common::token(s, "stranger").await;
    let (_, listed) = api(&app, &stranger, "GET", "/api/v1/campaigns", None).await;
    assert_eq!(listed["data"].as_array().unwrap().len(), 0, "{listed}");
    let (status, _) = api(
        &app,
        &stranger,
        "GET",
        &format!("/api/v1/campaigns/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_page_shows_each_consumer_and_publishes_once_people_made_the_library_pr() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let tmp = scratch();
    let library = repo(s, "shared-money", None).await;
    let cart = repo(s, "svc-cart", Some("shared-money-2")).await;
    let refund = repo(s, "svc-refund", Some("shared-money-2")).await;
    let admin = RepoAdmin::new(modes(&tmp.0), Secrets::none());
    let app = router_with(s.clone(), common::auth(s), Some(admin));
    let token = common::token(s, "mai").await;
    let who = common::sign_in(s, "mai@example.com").await;
    for r in [library, cart, refund] {
        common::grant(s, "mai", r, RepoRole::Maintainer).await;
        common::grant(s, "mai@example.com", r, RepoRole::Maintainer).await;
    }
    // People make the library's PR: no library recipe, no library job.
    let (status, made) = api(
        &app,
        &token,
        "POST",
        "/api/v1/campaigns",
        Some(json!({
            "name": "money two",
            "library_repo": library.0,
            "library": "shared-money",
            "from_version": "1",
            "to_version": "2.0",
            "recipe": "shared-money-2",
            "consumers": [cart.0, refund.0],
            "budget_usd": 8.0,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert!(made["data"]["library_job"].is_null(), "{made}");
    let id = made["data"]["id"].as_i64().unwrap();

    let page = |uri: &'static str| {
        Request::get(uri)
            .header(header::HOST, "localhost:8080")
            .header(header::COOKIE, &who.cookie)
            .body(Body::empty())
            .unwrap()
    };
    let resp = app.clone().oneshot(page("/campaigns")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let html = String::from_utf8(
        resp.into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("money two"), "{html}");
    assert!(
        html.contains("svc-cart") && html.contains("svc-refund"),
        "{html}"
    );
    assert!(html.contains("Made by people"), "{html}");
    assert!(html.contains(&format!("/campaigns/{id}/publish")), "{html}");

    let form = Request::post(format!("/campaigns/{id}/publish"))
        .header(header::HOST, "localhost:8080")
        .header(header::ORIGIN, "http://localhost:8080")
        .header(header::COOKIE, &who.cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("_csrf={}", who.csrf)))
        .unwrap();
    let resp = app.clone().oneshot(form).await.unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        resp.headers()[header::LOCATION],
        "/campaigns?done=published"
    );
    let c = s
        .campaign(aegis_store::CampaignId(id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c.state, aegis_store::CampaignState::FannedOut);
    assert!(c.consumers.iter().all(|x| x.job.is_some()));
    let resp = app.clone().oneshot(page("/campaigns")).await.unwrap();
    let html = String::from_utf8(
        resp.into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(
        !html.contains(&format!("/campaigns/{id}/publish")),
        "{html}"
    );
}

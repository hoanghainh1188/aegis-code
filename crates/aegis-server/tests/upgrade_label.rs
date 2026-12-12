//! #815: a tracker label naming a recipe, `aegis-upgrade:<recipe>`, queues
//! an `upgrade` job running that recipe on the labeled issue's repo, when
//! the person who put the label on can write to it and the repo approved
//! the recipe. Anything else is refused, and no job is made.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aegis_lifecycle::{ModeConfig, Modes};
use aegis_secrets::Secrets;
use aegis_server::upgrade_job::LabelUpgrade;
use aegis_server::webhook::{
    COMMENT_TOKEN_ENV, DEFAULT_MAX_BODY_BYTES, GITHUB_SECRET_ENV, GitHubNotifier, WebhookConfig,
};
use aegis_store::testing::test_db;
use aegis_store::{JobId, JobSource, JobStatus, ModeName, NewRepo, Store};
use axum::Router;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
    let dir = std::env::temp_dir().join(format!("aegis-label-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

fn secrets() -> Secrets {
    Secrets::fixed([
        (GITHUB_SECRET_ENV, HOOK_SECRET),
        (COMMENT_TOKEN_ENV, "comment-token"),
    ])
}

/// `acme/shop`, which approved the recipe `boot-3` only.
async fn repo(s: &Store) {
    s.create_repo(&NewRepo {
        slug: "shop".into(),
        url: "https://github.com/acme/shop".into(),
        default_branch: "main".into(),
        language: "rust".into(),
        mode: ModeName::POC,
        max_concurrent_jobs: 1,
        config: json!({
            "sonar": null,
            "fork": { "owner": "acme", "name": "shop", "token_env": "AEGIS_TEST_FORK_TOKEN" },
            "upgrade_recipes": [{
                "name": "boot-3",
                "version": "2026.12",
                "command": ["./upgrade.sh"],
            }],
        }),
    })
    .await
    .unwrap();
}

fn hooks(s: &Store, github_api: &str, state_dir: &std::path::Path) -> Router {
    let mut cfg = ModeConfig::from_toml(POC).unwrap();
    cfg.run.state_dir = state_dir.join("state");
    let modes = Modes::new(Some(cfg), None).unwrap();
    aegis_server::webhook::router(
        s.clone(),
        WebhookConfig {
            notifier: Some(GitHubNotifier::new(github_api, secrets())),
            secrets: secrets(),
            label: "aegis".into(),
            burst: 100,
            per_minute: 600,
            gitlab_notifier: None,
            bitbucket_notifier: None,
            bitbucket_dc_notifier: None,
            azure_devops_notifier: None,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            modes: Some(Arc::new(modes)),
            app: None,
        },
    )
}

/// `sender` put `label` on the issue `number` of `acme/shop`, which `bob`
/// opened.
async fn labeled(app: &Router, delivery: &str, number: u64, label: &str, sender: &str) -> Value {
    use hmac::{Hmac, KeyInit, Mac};
    let body = json!({
        "action": "labeled",
        "label": { "name": label },
        "issue": { "number": number, "user": { "login": "bob", "type": "User" } },
        "repository": { "full_name": "acme/shop", "html_url": "https://github.com/acme/shop" },
        "sender": { "login": sender, "type": "User" }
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
        .header("x-github-event", "issues")
        .header("x-github-delivery", delivery)
        .header("x-hub-signature-256", format!("sha256={hex}"))
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert!(response.status().is_success(), "{delivery}");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    answer["data"].clone()
}

#[tokio::test]
async fn an_upgrade_label_from_a_writer_queues_its_recipe_once() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    repo(s).await;
    let tmp = scratch();
    let github = MockServer::start().await;
    for (login, permission) in [("lan", "write"), ("eve", "read")] {
        Mock::given(method("GET"))
            .and(path(format!(
                "/repos/acme/shop/collaborators/{login}/permission"
            )))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "permission": permission })),
            )
            .mount(&github)
            .await;
    }
    let app = hooks(s, &github.uri(), &tmp.0);

    // Someone who can only read is refused, though the recipe is approved.
    let answer = labeled(&app, "d-1", 12, "aegis-upgrade:boot-3", "eve").await;
    assert_eq!(answer["status"], "refused", "{answer}");
    assert!(
        answer["reason"].as_str().unwrap().contains("cannot write"),
        "{answer}"
    );
    // A recipe the repo never approved is refused, never a bug-fix job.
    let answer = labeled(&app, "d-2", 12, "aegis-upgrade:node-22", "lan").await;
    assert_eq!(answer["status"], "refused", "{answer}");
    assert!(
        answer["reason"].as_str().unwrap().contains("node-22"),
        "{answer}"
    );
    // Nothing was queued by either.
    assert!(
        s.claim_job("w", Duration::from_secs(60), 10)
            .await
            .unwrap()
            .is_none()
    );

    // A writer's label on an approved recipe queues the upgrade job.
    let answer = labeled(&app, "d-3", 12, "aegis-upgrade:boot-3", "lan").await;
    assert_eq!(answer["status"], "queued", "{answer}");
    let id = JobId(answer["job_id"].as_i64().unwrap());
    let job = s.job(id).await.unwrap().unwrap();
    assert_eq!(job.source, JobSource::Upgrade);
    assert_eq!(job.status, JobStatus::Queued);
    assert_eq!(job.issue_ref, "upgrade:boot-3 acme/shop#12");
    // The worker reads the recipe and the labeled issue back from it.
    assert_eq!(
        LabelUpgrade::from_ref(&job.issue_ref),
        Some(LabelUpgrade {
            recipe: "boot-3".into(),
            issue_ref: "acme/shop#12".into(),
        })
    );

    // The label delivered again finds the live job.
    let answer = labeled(&app, "d-4", 12, "aegis-upgrade:boot-3", "lan").await;
    assert_eq!(answer["status"], "already_queued", "{answer}");
    assert_eq!(answer["job_id"].as_i64(), Some(id.0));
}

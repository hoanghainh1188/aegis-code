//! #870: every forge client reads its answers up to a bound, asks once
//! more when the forge turns a request away for now, and calls a 429 or
//! a 5xx transient alike.

use aegis_pr::{Bitbucket, GitHub, GitLab, PrError};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

fn repository() -> serde_json::Value {
    json!({
        "full_name": "acme/app",
        "links": { "html": { "href": "https://bitbucket.org/acme/app" } },
        "has_issues": true,
    })
}

/// A 429 with `Retry-After` is waited out and asked once more.
#[tokio::test]
async fn a_429_is_asked_again_after_its_retry_after() {
    let server = MockServer::start().await;
    let at = "/repos/me/typst/collaborators/lan/permission";
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "permission": "write" })))
        .expect(1)
        .mount(&server)
        .await;
    let github = GitHub::new(&server.uri(), "me", "typst", "t").unwrap();
    let started = std::time::Instant::now();
    assert_eq!(github.permission("lan").await.unwrap(), "write");
    assert!(started.elapsed() >= std::time::Duration::from_secs(1));
}

/// A gateway failure is asked again on a read, and what stays failed is
/// transient: a job waits it out.
#[tokio::test]
async fn a_read_is_asked_again_once_after_a_gateway_failure() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/2.0/repositories/acme/app"))
        .respond_with(ResponseTemplate::new(503).insert_header("retry-after", "0"))
        .expect(2)
        .mount(&server)
        .await;
    let bitbucket = Bitbucket::new(&format!("{}/2.0", server.uri()), "acme", "app", "t").unwrap();
    let e = bitbucket.access().await.unwrap_err();
    assert!(matches!(e, PrError::Bitbucket { status: 503, .. }), "{e}");
    assert!(e.is_transient());
}

/// A POST the forge may have carried out is not sent twice.
#[tokio::test]
async fn a_post_is_not_sent_again_after_a_gateway_failure() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/me/typst/issues/7/comments"))
        .respond_with(ResponseTemplate::new(502))
        .expect(1)
        .mount(&server)
        .await;
    let github = GitHub::new(&server.uri(), "me", "typst", "t").unwrap();
    let e = github.comment_on_issue(7, "hi").await.unwrap_err();
    assert!(matches!(e, PrError::GitHub { status: 502, .. }), "{e}");
    assert!(e.is_transient());
}

/// An answer past the bound is an error that says so, not memory.
#[tokio::test]
async fn an_answer_past_the_bound_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/acme%2Fapp/members/all/1"))
        .respond_with(ResponseTemplate::new(200).set_body_string("x".repeat(MAX_ANSWER_BYTES + 1)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/2.0/repositories/acme/app"))
        .respond_with(ResponseTemplate::new(200).set_body_string("x".repeat(MAX_ANSWER_BYTES + 1)))
        .mount(&server)
        .await;
    let gitlab = GitLab::new(&format!("{}/api/v4", server.uri()), "acme/app", "t").unwrap();
    let e = gitlab.member_access(1).await.unwrap_err();
    assert!(
        matches!(&e, PrError::GitLab { status: 200, message } if message.contains("an answer over")),
        "{e}"
    );
    assert!(!e.is_transient());
    let bitbucket = Bitbucket::new(&format!("{}/2.0", server.uri()), "acme", "app", "t").unwrap();
    let e = bitbucket.access().await.unwrap_err();
    assert!(e.to_string().contains("an answer over"), "{e}");
}

/// Within the bound, the answer reads as before.
#[tokio::test]
async fn an_answer_within_the_bound_reads() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/2.0/repositories/acme/app"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repository()))
        .mount(&server)
        .await;
    let bitbucket = Bitbucket::new(&format!("{}/2.0", server.uri()), "acme", "app", "t").unwrap();
    assert_eq!(bitbucket.access().await.unwrap().path, "acme/app");
}

/// A job's log past the bound keeps its end: the failure is there.
#[tokio::test]
async fn a_long_log_keeps_its_end() {
    let server = MockServer::start().await;
    let base = "/api/v4/projects/acme%2Fapp";
    Mock::given(method("GET"))
        .and(path(format!("{base}/pipelines/9")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 9, "status": "failed", "web_url": "https://gitlab.example.com/p/9",
            "ref": "main", "sha": "abc"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{base}/pipelines/9/jobs")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": 3, "name": "test", "stage": "test", "web_url": "https://gitlab.example.com/j/3" }
        ])))
        .mount(&server)
        .await;
    let log = format!(
        "{}\nFAILED: the end",
        "noise\n".repeat(MAX_ANSWER_BYTES / 6 + 1)
    );
    Mock::given(method("GET"))
        .and(path(format!("{base}/jobs/3/trace")))
        .respond_with(ResponseTemplate::new(200).set_body_string(log))
        .mount(&server)
        .await;
    let gitlab = GitLab::new(&format!("{}/api/v4", server.uri()), "acme/app", "t").unwrap();
    let run = gitlab.failed_pipeline(9).await.unwrap();
    assert!(
        run.failed[0].log_tail.ends_with("FAILED: the end"),
        "{}",
        &run.failed[0].log_tail
    );
}

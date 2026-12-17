//! #869: a review round reads every page of a long listing, up to a
//! bound, and never loses the newest feedback: GitHub's from its `Link`
//! header (the first page, then back from the last), GitLab's from
//! `X-Next-Page`, newest first.

use aegis_pr::{GitHub, GitLab, NoteAt};
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn review(body: &str, at: &str) -> Value {
    json!({
        "user": { "login": "lan", "type": "User" },
        "author_association": "MEMBER",
        "body": body,
        "state": "COMMENTED",
        "submitted_at": at,
    })
}

#[tokio::test]
async fn github_reviews_are_read_from_every_page() {
    let server = MockServer::start().await;
    let reviews = "/repos/me/typst/pulls/12/reviews";
    let page = |n: u32| format!("{}{reviews}?per_page=100&page={n}", server.uri());
    Mock::given(method("GET"))
        .and(path(reviews))
        .and(query_param_is_missing("page"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!(r#"<{}>; rel="next", <{}>; rel="last""#, page(2), page(3)).as_str(),
                )
                .set_body_json(json!([review("oldest", "2026-01-01T00:00:00Z")])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(reviews))
        .and(query_param("page", "3"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!(r#"<{}>; rel="prev", <{}>; rel="first""#, page(2), page(1)).as_str(),
                )
                .set_body_json(json!([review("newest", "2026-01-03T00:00:00Z")])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(reviews))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!(r#"<{}>; rel="prev", <{}>; rel="next""#, page(1), page(3)).as_str(),
                )
                .set_body_json(json!([review("middle", "2026-01-02T00:00:00Z")])),
        )
        .expect(1)
        .mount(&server)
        .await;
    for listing in ["pulls/12/comments", "issues/12/comments"] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/me/typst/{listing}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
    }
    let github = GitHub::new(&server.uri(), "me", "typst", "t").unwrap();
    let notes = github.review_notes(12).await.unwrap();
    let bodies: Vec<&str> = notes.iter().map(|n| n.body.as_str()).collect();
    assert_eq!(bodies, ["oldest", "middle", "newest"]);
}

/// A `Link` to another host is not followed: the token stays on the API.
#[tokio::test]
async fn github_does_not_follow_a_link_off_its_api() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/me/typst/pulls/12/reviews"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    r#"<https://elsewhere.example/steal?page=9>; rel="last""#,
                )
                .set_body_json(json!([review("only", "2026-01-01T00:00:00Z")])),
        )
        .mount(&server)
        .await;
    for listing in ["pulls/12/comments", "issues/12/comments"] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/me/typst/{listing}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
    }
    let github = GitHub::new(&server.uri(), "me", "typst", "t").unwrap();
    let notes = github.review_notes(12).await.unwrap();
    assert_eq!(notes.len(), 1);
}

#[tokio::test]
async fn gitlab_notes_are_read_from_every_page_newest_first() {
    let server = MockServer::start().await;
    let base = "/api/v4/projects/acme%2Fapp";
    let note = |body: &str, at: &str| {
        json!({
            "author": { "id": 1, "username": "lan", "bot": false },
            "body": body, "system": false, "created_at": at,
        })
    };
    Mock::given(method("GET"))
        .and(path(format!("{base}/merge_requests/4/notes")))
        .and(query_param("sort", "desc"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-next-page", "2")
                .set_body_json(json!([note("newest", "2026-01-02T00:00:00Z")])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{base}/merge_requests/4/notes")))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-next-page", "")
                .set_body_json(json!([note("oldest", "2026-01-01T00:00:00Z")])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{base}/members/all/1")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "access_level": 30 })))
        .mount(&server)
        .await;
    let gitlab = GitLab::new(&format!("{}/api/v4", server.uri()), "acme/app", "t").unwrap();
    let notes = gitlab.merge_request_notes(4).await.unwrap();
    let read: Vec<(&str, &NoteAt)> = notes.iter().map(|n| (n.body.as_str(), &n.at)).collect();
    assert_eq!(
        read,
        [
            ("oldest", &NoteAt::Conversation),
            ("newest", &NoteAt::Conversation)
        ]
    );
}

//! The dashboard and the reviewer's pages (#28): KPIs that match the
//! ledger's report, a review form that writes `review` to the ledger with
//! the time it took, and pages that stay on known hosts and behind the CSP.
//! Here as an admin; who may see what is in `auth.rs`.

use crate::common;

use aegis_ledger::{
    IssueId, Kpi, LedgerEvent, LedgerStore, Outcome, Report, Review, ReviewVerdict, Tier,
    TokenCounts, report,
};
use aegis_server::api::router;
use aegis_server::auth::Signer;
use aegis_server::web::dashboard_kpis;
use aegis_server::web::opened_at_signature;
use aegis_store::testing::test_db;
use aegis_store::{JobEnd, JobId, JobSource, ModeName, NewJob, NewRepo, RepoId, Store};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: String,
}

/// The pages, and an admin's browser.
struct App {
    router: Router,
    browser: common::Browser,
}

async fn app(store: &Store) -> App {
    common::admin(store, "admin@example.test").await;
    App {
        router: router(store.clone(), common::auth(store)),
        browser: common::sign_in(store, "admin@example.test").await,
    }
}

async fn send(app: &App, request: Request<Body>) -> Answer {
    let response = app.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn get(app: &App, uri: &str) -> Answer {
    let request = Request::get(uri)
        .header(header::HOST, "localhost:8080")
        .header(header::COOKIE, &app.browser.cookie)
        .body(Body::empty())
        .unwrap();
    send(app, request).await
}

/// With the session's CSRF token, as `form_guard.html` adds it.
async fn post_form(app: &App, uri: &str, form: &str) -> Answer {
    let request = Request::post(uri)
        .header(header::HOST, "localhost:8080")
        .header(header::ORIGIN, "http://localhost:8080")
        .header(header::COOKIE, &app.browser.cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("{form}&_csrf={}", app.browser.csrf)))
        .unwrap();
    send(app, request).await
}

async fn repo(s: &Store, slug: &str, language: &str) -> RepoId {
    s.create_repo(&NewRepo {
        slug: slug.into(),
        url: format!("https://github.com/x/{slug}"),
        default_branch: "main".into(),
        language: language.into(),
        mode: ModeName::POC,
        max_concurrent_jobs: 1,
        config: json!({}),
    })
    .await
    .unwrap()
    .id
}

fn call(cost_usd: f64, tier: Tier) -> LedgerEvent {
    LedgerEvent::ModelCall {
        tier,
        model: "core".into(),
        tokens: TokenCounts {
            input: 10,
            cache_read: 90,
            ..TokenCounts::default()
        },
        cost_usd,
    }
}

/// A job of `repo` whose ledger holds `events`, ended with `outcome`.
async fn job(
    s: &Store,
    repo: RepoId,
    key: &str,
    outcome: Option<Outcome>,
    events: &[LedgerEvent],
) -> JobId {
    let job = s
        .create_job(&NewJob {
            repo_id: repo,
            issue_ref: format!("x/y#{key}"),
            ledger_key: IssueId::parse(key).unwrap(),
            source: JobSource::Cli,
            priority: None,
            sla_deadline: None,
        })
        .await
        .unwrap();
    let ledger = s.ledger();
    for event in events {
        ledger.append(&job.ledger_key, event).await.unwrap();
    }
    if let Some(outcome) = outcome {
        let finished = LedgerEvent::Finished {
            outcome,
            wall_time_s: 120.0,
        };
        ledger.append(&job.ledger_key, &finished).await.unwrap();
        s.end_job(job.id, JobEnd::Done(outcome)).await.unwrap();
    }
    job.id
}

fn reviewed(verdict: ReviewVerdict, lines_edited: u32, minutes: f64) -> LedgerEvent {
    LedgerEvent::Reviewed(Review {
        verdict,
        lines_edited,
        review_minutes: minutes,
        broke_tests: false,
    })
}

#[tokio::test]
async fn the_dashboard_matches_the_ledger_report() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let typst = repo(s, "typst", "Rust").await;
    let scrapy = repo(s, "scrapy", "python").await;
    let accepted = reviewed(ReviewVerdict::Accepted, 0, 2.0);
    let edited = reviewed(ReviewVerdict::AcceptedWithEdits, 12, 4.0);
    job(
        s,
        typst,
        "typst-1",
        Some(Outcome::PrOpened),
        &[call(1.0, Tier::Core), accepted.clone()],
    )
    .await;
    job(
        s,
        typst,
        "typst-2",
        Some(Outcome::StoppedSteps),
        &[call(3.0, Tier::Expert)],
    )
    .await;
    job(s, typst, "typst-3", None, &[call(9.0, Tier::Core)]).await;
    job(
        s,
        scrapy,
        "scrapy-1",
        Some(Outcome::PrOpened),
        &[call(0.5, Tier::Core), edited],
    )
    .await;
    job(
        s,
        scrapy,
        "scrapy-2",
        Some(Outcome::PrOpened),
        &[call(0.5, Tier::Core), accepted],
    )
    .await;
    // A CLI run in the same ledger, outside any job.
    let cli = IssueId::parse("eval-7-r1").unwrap();
    s.ledger()
        .append(&cli, &call(2.0, Tier::Core))
        .await
        .unwrap();
    let end = LedgerEvent::Finished {
        outcome: Outcome::StoppedBudget,
        wall_time_s: 1.0,
    };
    s.ledger().append(&cli, &end).await.unwrap();

    // What `aegis-local report` prints for this ledger.
    let records = report::records(&s.ledger()).await.unwrap();
    let report = Report::<String>::all(&records).to_string();
    assert!(
        report.contains("| Accepted PRs (≤ 10 lines edited) | 40% (2/5) |"),
        "{report}"
    );
    assert!(
        report.contains("| Cost per issue, failures included | $1.40 |"),
        "{report}"
    );

    let d = dashboard_kpis(s).await.unwrap();
    assert_eq!(d.total, Kpi::from_records(&records));
    let label = |g: &aegis_server::web::Group| g.label.clone();
    assert_eq!(
        d.languages.iter().map(label).collect::<Vec<_>>(),
        ["outside jobs (CLI, eval)", "python", "rust"]
    );
    let rust = &d.languages[2].kpi;
    assert_eq!((rust.runs, rust.accepted, rust.expert_runs), (2, 1, 1));
    let python = &d.languages[1].kpi;
    assert_eq!((python.runs, python.accepted), (2, 1));
    assert_eq!(
        d.repos.iter().map(label).collect::<Vec<_>>()[1..],
        ["scrapy", "typst"]
    );
    let week: usize = d.weeks.iter().map(|g| g.kpi.runs).sum();
    assert_eq!(week, 4, "jobs only, by week");

    let app = app(s).await;
    let page = get(&app, "/").await;
    assert_eq!(page.status, StatusCode::OK);
    for value in [
        "40% (2/5)",
        "$1.40",
        "3.0 min",
        "90%",
        "50% (1/2)",
        "20% (1/5)",
    ] {
        assert!(
            page.body.contains(value),
            "{value} missing from the dashboard"
        );
    }
    // No job was triaged (#497): no triage table.
    assert!(!page.body.contains("Triage, recorded only"));
    db.drop().await;
}

#[tokio::test]
async fn the_dashboard_counts_the_shadow_triage_and_the_job_page_hides_it() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let typst = repo(s, "typst", "rust").await;
    let triaged = LedgerEvent::Triaged {
        triage: aegis_ledger::Triage {
            category: aegis_ledger::TriageCategory::OpsOrConfig,
            confidence: 0.7,
            reason: "Reads like a timeout in the gateway.".into(),
        },
    };
    let id = job(
        s,
        typst,
        "typst-11",
        Some(Outcome::PrOpened),
        &[
            triaged,
            call(1.0, Tier::Core),
            reviewed(ReviewVerdict::Accepted, 0, 2.0),
        ],
    )
    .await;
    let d = dashboard_kpis(s).await.unwrap();
    let ops = d
        .triage
        .rows
        .iter()
        .find(|r| r.category == Some(aegis_ledger::TriageCategory::OpsOrConfig))
        .unwrap();
    assert_eq!((ops.jobs, ops.prs, ops.accepted), (1, 1, 1));

    let app = app(s).await;
    let page = get(&app, "/").await;
    assert!(page.body.contains("Triage, recorded only"), "{}", page.body);
    assert!(
        page.body.contains("<th scope=\"row\">ops_or_config</th>"),
        "{}",
        page.body
    );
    // The job's page, which reviewers read, does not show it.
    let job_page = get(&app, &format!("/jobs/{}", id.0)).await;
    assert_eq!(job_page.status, StatusCode::OK);
    assert!(!job_page.body.contains("ops_or_config"));
    assert!(!job_page.body.contains("timeout in the gateway"));
    db.drop().await;
}

#[tokio::test]
async fn a_review_from_the_form_lands_in_the_ledger() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let typst = repo(s, "typst", "rust").await;
    let hidden = LedgerEvent::HiddenTests {
        passed: false,
        duration_s: 3.0,
    };
    let id = job(
        s,
        typst,
        "typst-9",
        Some(Outcome::PrOpened),
        &[call(1.0, Tier::Core), hidden],
    )
    .await;
    let stopped = job(s, typst, "typst-10", Some(Outcome::StoppedBudget), &[]).await;
    let app = app(s).await;

    let form = get(&app, &format!("/jobs/{}/review", id.0)).await;
    assert_eq!(form.status, StatusCode::OK);
    let csp = form.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    let nonce = csp
        .split("'nonce-")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap();
    assert!(
        form.body.contains(&format!("nonce=\"{nonce}\"")),
        "{}",
        form.body
    );
    assert!(
        !csp.contains("unsafe-inline") && !csp.contains("http"),
        "{csp}"
    );
    // #789: the design system's fonts come from this server only.
    assert!(csp.contains("font-src 'self'"), "{csp}");
    assert!(!form.body.contains("<script>"), "no inline script");
    assert!(form.body.contains("name=\"opened_at\""));
    // Neither the form nor the job's history tells the hidden test result.
    let history = get(&app, &format!("/jobs/{}", id.0)).await;
    assert_eq!(history.status, StatusCode::OK);
    for page in [&form.body, &history.body] {
        let told = ["HiddenTests", "hidden_tests", "test ẩn", "hidden test"];
        assert!(!told.iter().any(|t| page.contains(t)), "{page}");
    }

    assert!(form.body.contains("name=\"_csrf\""));
    // The form signed a time 90 s ago for this job and this reviewer.
    let opened_at =
        (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64 - 90_000;
    let sig = opened_at_signature(
        &Signer::new(common::KEY.as_bytes()),
        id,
        app.browser.user,
        opened_at,
    );
    let fields = format!(
        "verdict=accepted_with_edits&lines_edited=3&opened_at={opened_at}&opened_sig={sig}"
    );
    let sent = post_form(&app, &format!("/jobs/{}/review", id.0), &fields).await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER, "{}", sent.body);
    assert_eq!(
        sent.headers[header::LOCATION],
        format!("/jobs/{}?done=reviewed", id.0)
    );
    let record = s
        .record(&IssueId::parse("typst-9").unwrap())
        .await
        .unwrap()
        .unwrap();
    let review = record.review.unwrap();
    assert_eq!(
        (review.verdict, review.lines_edited),
        (ReviewVerdict::AcceptedWithEdits, 3)
    );
    assert!(
        (1.4..1.7).contains(&review.review_minutes),
        "{}",
        review.review_minutes
    );
    assert!(!review.broke_tests);

    let again = post_form(&app, &format!("/jobs/{}/review", id.0), &fields).await;
    assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        again.body.contains("already has a review"),
        "{}",
        again.body
    );
    let replace = format!(
        "verdict=rejected&lines_edited=0&broke_tests=on&replace=on&opened_at={opened_at}&opened_sig={sig}"
    );
    let replaced = post_form(&app, &format!("/jobs/{}/review", id.0), &replace).await;
    assert_eq!(replaced.status, StatusCode::SEE_OTHER);
    let record = s
        .record(&IssueId::parse("typst-9").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        record.review.map(|r| (r.verdict, r.broke_tests)),
        Some((ReviewVerdict::Rejected, true))
    );

    let bad = post_form(
        &app,
        &format!("/jobs/{}/review", id.0),
        &format!("verdict=accepted&lines_edited=x&opened_at={opened_at}&opened_sig={sig}"),
    )
    .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(bad.body.contains("lines edited"), "{}", bad.body);
    let no_pr = get(&app, &format!("/jobs/{}/review", stopped.0)).await;
    assert_eq!(no_pr.status, StatusCode::CONFLICT);
    db.drop().await;
}

/// #562: the review form records a verdict for the measures and does
/// nothing to the PR. The form says so, links the PR, and says where it is
/// approved or merged and how the agent is asked for changes; the job page
/// says it again once the review is in.
#[tokio::test]
async fn the_review_form_says_it_records_a_verdict_not_what_happens_to_the_pr() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let demo = repo(s, "demo", "go").await;
    let lease = std::time::Duration::from_secs(60);
    let mut jobs = Vec::new();
    for (key, pr) in [
        ("demo-1", "https://github.com/acme/demo/pull/5"),
        ("demo-2", "https://gitlab.com/acme/demo/-/merge_requests/6"),
    ] {
        let id = job(s, demo, key, None, &[call(1.0, Tier::Core)]).await;
        let claim = s.claim_job("w", lease, 10).await.unwrap().unwrap();
        assert_eq!(claim.job.id, id);
        let opened = aegis_store::AttemptEnd::Done {
            outcome: Outcome::PrOpened,
            reason: None,
            pr_url: Some(pr.into()),
            patch: None,
            diagnosis: None,
        };
        s.finish_attempt(&claim.run, "w", &opened).await.unwrap();
        jobs.push((id, pr));
    }
    let app = app(s).await;

    let (github, github_pr) = jobs[0];
    let form = get(&app, &format!("/jobs/{}/review", github.0)).await;
    assert_eq!(form.status, StatusCode::OK, "{}", form.body);
    for said in [
        "does not approve, merge or change the pull request",
        &format!("href=\"{github_pr}\""),
        "Request changes",
        "<code>/aegis fix</code>",
    ] {
        assert!(form.body.contains(said), "{said}: {}", form.body);
    }
    let (gitlab, _) = jobs[1];
    let form = get(&app, &format!("/jobs/{}/review", gitlab.0)).await;
    assert!(
        form.body
            .contains("does not approve, merge or change the merge request"),
        "{}",
        form.body
    );

    let opened_at =
        (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64 - 60_000;
    let sig = opened_at_signature(
        &Signer::new(common::KEY.as_bytes()),
        github,
        app.browser.user,
        opened_at,
    );
    let sent = post_form(
        &app,
        &format!("/jobs/{}/review", github.0),
        &format!("verdict=accepted&lines_edited=0&opened_at={opened_at}&opened_sig={sig}"),
    )
    .await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER, "{}", sent.body);
    let back = get(&app, sent.headers[header::LOCATION].to_str().unwrap()).await;
    assert!(
        back.body.contains("Review recorded for the measures"),
        "{}",
        back.body
    );
    assert!(
        back.body.contains("The PR itself is unchanged"),
        "{}",
        back.body
    );
    db.drop().await;
}

#[tokio::test]
async fn pages_stay_on_known_hosts_and_refuse_cross_site_forms() {
    let Some(db) = test_db().await else { return };
    let typst = repo(&db.store, "typst", "rust").await;
    let id = job(&db.store, typst, "typst-5", Some(Outcome::PrOpened), &[]).await;
    let app = app(&db.store).await;

    let rebound = Request::get("/")
        .header(header::HOST, "evil.test")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, rebound).await.status, StatusCode::FORBIDDEN);
    let cross = Request::post(format!("/jobs/{}/review", id.0))
        .header(header::HOST, "localhost:8080")
        .header("sec-fetch-site", "cross-site")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("verdict=accepted&lines_edited=0&opened_at=0"))
        .unwrap();
    assert_eq!(send(&app, cross).await.status, StatusCode::FORBIDDEN);
    assert!(
        db.store
            .record(&IssueId::parse("typst-5").unwrap())
            .await
            .unwrap()
            .is_none_or(|r| r.review.is_none())
    );

    let script = get(&app, "/static/htmx-2.0.11.min.js").await;
    assert_eq!(script.status, StatusCode::OK);
    assert_eq!(script.headers[header::CONTENT_TYPE], "text/javascript");
    assert!(
        script.headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    // #375: pages name the stylesheet by its hash, kept for good; the bare
    // URL still answers but is asked for again.
    let page = get(&app, "/").await;
    let href = page
        .body
        .split(r#"rel="stylesheet" href=""#)
        .nth(1)
        .unwrap();
    let href = &href[..href.find('"').unwrap()];
    assert!(href.starts_with("/static/app.css?v="), "{href}");
    let css = get(&app, href).await;
    assert_eq!(css.status, StatusCode::OK);
    assert!(
        css.headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let bare = get(&app, "/static/app.css").await;
    assert_eq!(bare.status, StatusCode::OK);
    assert_eq!(bare.headers[header::CACHE_CONTROL], "no-cache");
    // #789: the stylesheet's fonts are served, kept for good, and only
    // those; a KPI's verdict is in words as well as colour.
    let font = get(&app, "/static/fonts/be-vietnam-pro-v12-400-latin.woff2").await;
    assert_eq!(font.status, StatusCode::OK);
    assert_eq!(font.headers[header::CONTENT_TYPE], "font/woff2");
    assert!(
        font.headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let other = get(&app, "/static/fonts/..%2Fapp.css").await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    assert!(
        page.body.contains("meets the target") || page.body.contains("misses the target"),
        "{}",
        page.body
    );
    let table = Request::get("/jobs?repo_id=&status=done")
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &app.browser.cookie)
        .header("hx-request", "true")
        .body(Body::empty())
        .unwrap();
    let table = send(&app, table).await;
    assert_eq!(table.status, StatusCode::OK);
    assert!(
        !table.body.contains("<html") && table.body.contains("typst-5"),
        "{}",
        table.body
    );
    let bad = get(&app, "/jobs?status=nope").await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    // The API keeps its JSON envelope.
    assert_eq!(get(&app, "/api/v1/health").await.status, StatusCode::OK);
    db.drop().await;
}

/// #245: a PR's review rounds are listed on its job page with what the PR
/// cost in all, a round is not reviewed on its own, and the dashboard
/// counts a round's cost with its PR, not as a run.
#[tokio::test]
async fn a_prs_review_rounds_show_on_its_job_and_count_with_it() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let demo = repo(s, "demo", "go").await;
    let lease = std::time::Duration::from_secs(60);
    let opened = |pr: &str| aegis_store::AttemptEnd::Done {
        outcome: Outcome::PrOpened,
        reason: None,
        pr_url: Some(pr.into()),
        patch: None,
        diagnosis: None,
    };
    let finished = LedgerEvent::Finished {
        outcome: Outcome::PrOpened,
        wall_time_s: 60.0,
    };
    let root = job(
        s,
        demo,
        "demo-1",
        None,
        &[call(1.0, Tier::Core), finished.clone()],
    )
    .await;
    let claim = s.claim_job("w", lease, 10).await.unwrap().unwrap();
    let pr = "https://github.com/bot/demo/pull/5";
    s.finish_attempt(&claim.run, "w", &opened(pr))
        .await
        .unwrap();
    s.ledger()
        .append(
            &IssueId::parse("demo-1").unwrap(),
            &reviewed(ReviewVerdict::Accepted, 0, 4.0),
        )
        .await
        .unwrap();
    let round = s
        .review_job_by(root, &aegis_store::Actor::cli())
        .await
        .unwrap();
    for event in [call(0.5, Tier::Core), finished] {
        s.ledger().append(&round.ledger_key, &event).await.unwrap();
    }
    let claim = s.claim_job("w", lease, 10).await.unwrap().unwrap();
    assert_eq!(claim.job.id, round.id);
    s.finish_attempt(&claim.run, "w", &opened(pr))
        .await
        .unwrap();
    let app = app(s).await;

    for id in [root, round.id] {
        let page = get(&app, &format!("/jobs/{}", id.0)).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains("Review fix rounds"), "{}", page.body);
        assert!(
            page.body
                .contains(&format!("href=\"/jobs/{}\"", round.id.0)),
            "{}",
            page.body
        );
        assert!(
            page.body.contains("$1.50"),
            "the PR's cost in all: {}",
            page.body
        );
    }
    let round_page = get(&app, &format!("/jobs/{}", round.id.0)).await;
    assert!(
        round_page.body.contains(&format!(
            "opened by <a href=\"/jobs/{}\">job #{}</a>",
            root.0, root.0
        )),
        "{}",
        round_page.body
    );
    assert!(
        !round_page.body.contains("Review PR"),
        "{}",
        round_page.body
    );
    // #563: a round's PR is reviewed on the job that opened it. The jobs
    // list links the root's review only, and a round's review page leads
    // there instead of an error page.
    let list = get(&app, "/jobs").await;
    assert!(
        list.body
            .contains(&format!("href=\"/jobs/{}/review\"", root.0)),
        "{}",
        list.body
    );
    assert!(
        !list
            .body
            .contains(&format!("href=\"/jobs/{}/review\"", round.id.0)),
        "{}",
        list.body
    );
    let review = get(&app, &format!("/jobs/{}/review", round.id.0)).await;
    assert_eq!(review.status, StatusCode::SEE_OTHER, "{}", review.body);
    assert_eq!(
        review.headers[header::LOCATION],
        format!("/jobs/{}/review", root.0)
    );
    let posted = post_form(&app, &format!("/jobs/{}/review", round.id.0), "").await;
    assert_eq!(posted.status, StatusCode::CONFLICT, "{}", posted.body);
    assert!(
        posted.body.contains(&format!(
            "is a review round: its PR is reviewed on <a href=\"/jobs/{}/review\">job #{}</a>",
            root.0, root.0
        )),
        "{}",
        posted.body
    );

    let d = dashboard_kpis(s).await.unwrap();
    assert_eq!(
        (d.total.runs, d.total.prs_opened, d.total.accepted),
        (1, 1, 1)
    );
    assert_eq!(d.total.mean_cost_usd, Some(1.5));
    assert_eq!(d.total_review_rounds, Some(1.0));
    let home = get(&app, "/").await;
    assert!(home.body.contains("Review rounds / PR"), "{}", home.body);
    db.drop().await;
}

#[tokio::test]
async fn a_cve_job_is_created_from_the_jobs_page() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let typst = repo(s, "typst", "rust").await;
    let app = app(s).await;
    let page = get(&app, "/jobs").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("action=\"/jobs/cve\""), "{}", page.body);

    let sent = post_form(
        &app,
        "/jobs/cve",
        &format!(
            "repo_id={}&package=serde_json&version=1.0.140&advisory=RUSTSEC-2099-0001",
            typst.0
        ),
    )
    .await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER, "{}", sent.body);
    let job_page = sent.headers[header::LOCATION].to_str().unwrap().to_owned();
    let job = get(&app, &job_page).await;
    assert!(
        job.body
            .contains("cve:RUSTSEC-2099-0001 serde_json 1.0.140"),
        "{}",
        job.body
    );

    let bad = post_form(
        &app,
        "/jobs/cve",
        &format!("repo_id={}&package=-p&version=1&advisory=A-1", typst.0),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(
        bad.body.contains("not a plain package name"),
        "{}",
        bad.body
    );
    db.drop().await;
}

#[tokio::test]
async fn the_dashboard_breaks_down_ticket_sources_languages_and_bias_alerts() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let rust = repo(s, "acme-rust", "rust").await;
    let accepted = reviewed(ReviewVerdict::Accepted, 0, 2.0);
    // 5 English GitHub jobs accepted; 5 Japanese Jira jobs stopped at budget -> triggers alerts.
    for i in 1..=5 {
        let j = s
            .create_job(&NewJob {
                repo_id: rust,
                issue_ref: format!("acme/r#{i}"),
                ledger_key: IssueId::parse(format!("EN-{i}")).unwrap(),
                source: JobSource::Github,
                priority: None,
                sla_deadline: None,
            })
            .await
            .unwrap();
        let ledger = s.ledger();
        ledger
            .append(
                &j.ledger_key,
                &LedgerEvent::TicketMeta(aegis_ledger::TicketMeta {
                    programming_language: Some("rust".into()),
                    ticket_language: Some(aegis_ledger::TicketLanguage::En),
                    ticket_source: Some("github".into()),
                    repo: Some("acme-rust".into()),
                }),
            )
            .await
            .unwrap();
        ledger
            .append(&j.ledger_key, &call(0.4, Tier::Core))
            .await
            .unwrap();
        ledger
            .append(
                &j.ledger_key,
                &LedgerEvent::Finished {
                    outcome: Outcome::PrOpened,
                    wall_time_s: 10.0,
                },
            )
            .await
            .unwrap();
        ledger.append(&j.ledger_key, &accepted).await.unwrap();
        s.end_job(j.id, JobEnd::Done(Outcome::PrOpened))
            .await
            .unwrap();
    }
    for i in 1..=5 {
        let j = s
            .create_job(&NewJob {
                repo_id: rust,
                issue_ref: format!("ACME-{i}"),
                ledger_key: IssueId::parse(format!("JA-{i}")).unwrap(),
                source: JobSource::Jira,
                priority: None,
                sla_deadline: None,
            })
            .await
            .unwrap();
        let ledger = s.ledger();
        ledger
            .append(
                &j.ledger_key,
                &LedgerEvent::TicketMeta(aegis_ledger::TicketMeta {
                    programming_language: Some("rust".into()),
                    ticket_language: Some(aegis_ledger::TicketLanguage::Ja),
                    ticket_source: Some("jira".into()),
                    repo: Some("acme-rust".into()),
                }),
            )
            .await
            .unwrap();
        ledger
            .append(&j.ledger_key, &call(1.2, Tier::Expert))
            .await
            .unwrap();
        ledger
            .append(
                &j.ledger_key,
                &LedgerEvent::Finished {
                    outcome: Outcome::StoppedBudget,
                    wall_time_s: 30.0,
                },
            )
            .await
            .unwrap();
        s.end_job(j.id, JobEnd::Done(Outcome::StoppedBudget))
            .await
            .unwrap();
    }

    let app = app(s).await;
    let page = get(&app, "/").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("By ticket source"), "{}", page.body);
    assert!(
        page.body.contains("<th scope=\"row\">github</th>"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("<th scope=\"row\">jira</th>"),
        "{}",
        page.body
    );
    assert!(page.body.contains("By ticket language"), "{}", page.body);
    assert!(
        page.body.contains("<th scope=\"row\">en</th>"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("<th scope=\"row\">ja</th>"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("Bias investigation flags (#511)"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("low-accept, high-stop, high-cost"),
        "{}",
        page.body
    );
    db.drop().await;
}

/// #699: a shadow job is graded on the review form as the PR it would have
/// opened, and the dashboard shows how many a reviewer would merge, apart
/// from the PRs.
#[tokio::test]
async fn a_shadow_job_is_graded_and_the_dashboard_counts_it_apart() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let pilot = s
        .create_repo(&NewRepo {
            slug: "pilot".into(),
            url: "https://github.com/x/pilot".into(),
            default_branch: "main".into(),
            language: "rust".into(),
            mode: ModeName::POC,
            max_concurrent_jobs: 1,
            config: json!({ "shadow": true }),
        })
        .await
        .unwrap()
        .id;
    let graded = job(
        s,
        pilot,
        "pilot-1",
        Some(Outcome::Shadowed),
        &[call(1.0, Tier::Core)],
    )
    .await;
    job(s, pilot, "pilot-2", Some(Outcome::Shadowed), &[]).await;
    let app = app(s).await;

    let page = get(&app, &format!("/jobs/{}", graded.0)).await;
    assert!(page.body.contains("Grade shadow job"), "{}", page.body);
    let form = get(&app, &format!("/jobs/{}/review", graded.0)).await;
    assert_eq!(form.status, StatusCode::OK, "{}", form.body);
    assert!(
        form.body.contains("If it were a PR, would you merge it?"),
        "{}",
        form.body
    );
    assert!(!form.body.contains("Open PR in new tab"), "{}", form.body);
    // Before any grade, the rate is not a number yet.
    let before = get(&app, "/").await;
    assert!(
        before.body.contains("Shadow jobs a reviewer would merge"),
        "{}",
        before.body
    );

    let opened_at =
        (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64 - 60_000;
    let sig = opened_at_signature(
        &Signer::new(common::KEY.as_bytes()),
        graded,
        app.browser.user,
        opened_at,
    );
    let sent = post_form(
        &app,
        &format!("/jobs/{}/review", graded.0),
        &format!("verdict=accepted&lines_edited=0&opened_at={opened_at}&opened_sig={sig}"),
    )
    .await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER, "{}", sent.body);
    let record = s
        .record(&IssueId::parse("pilot-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        record.review.map(|r| r.verdict),
        Some(ReviewVerdict::Accepted)
    );

    let d = dashboard_kpis(s).await.unwrap();
    assert_eq!(
        (d.total.runs, d.total.shadowed, d.total.shadow_reviewed),
        (0, 2, 1)
    );
    assert_eq!(d.total.shadow_accept_rate(), Some(1.0));
    let after = get(&app, "/").await;
    assert!(after.body.contains("100% (1/1)"), "{}", after.body);
    assert!(
        after.body.contains("2 shadow jobs, 1 not graded"),
        "{}",
        after.body
    );
    db.drop().await;
}

//! `/jobs/{id}/review`: the reviewer's verdict on a job's PR, written to
//! the ledger with [`IssueLedger::reviewed`] as `aegis-local review` does.
//!
//! The reviewer does not type the review time (ADR 0005): the form carries
//! the moment the page was served, signed with the session key for that
//! job and that reviewer (#29), and the time is counted from it to the
//! submit. A changed or borrowed `opened_at` is refused. The page shows
//! neither the hidden test result nor anything derived from it.
//!
//! Needs the reviewer role in the job's repo. The review and its audit
//! entry are written in one transaction ([`Store::record_review`]).

use crate::auth::TenantStore;
use aegis_ledger::{Outcome, Review, ReviewVerdict};
use aegis_store::{Job, JobId, RepoRole, Store, StoreError, UserId};
use askama::Template;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect};
use axum::{Extension, Form};
use serde::Deserialize;

use super::jobs::record;
use super::patch::PatchView;
use super::{Me, Nonce, WebError, WebResult, job_for, render};
use crate::auth::{Access, Auth, Signer};

/// What `opened_at`'s signature is for.
const OPENED_AT_PURPOSE: &str = "review-opened-at";

/// A page older than this is refused: its time would not be a review's.
pub const REVIEW_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;
/// Clock difference tolerated between the page and the submit.
const CLOCK_SKEW_MS: i64 = 5_000;

/// Minutes from serving the form at `opened_at_ms` to its submit at
/// `now_ms`, both Unix milliseconds.
pub fn review_minutes(opened_at_ms: i64, now_ms: i64) -> Result<f64, &'static str> {
    let elapsed = now_ms - opened_at_ms;
    if elapsed < -CLOCK_SKEW_MS {
        return Err("page open timestamp is in the future; reload the page");
    }
    if elapsed > REVIEW_MAX_AGE_MS {
        return Err("page was open for more than 24 hours; reload the page and review again");
    }
    Ok(elapsed.max(0) as f64 / 60_000.0)
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000)
        .unwrap_or(i64::MAX)
}

fn verdict(text: &str) -> Option<ReviewVerdict> {
    match text {
        "accepted" => Some(ReviewVerdict::Accepted),
        "accepted_with_edits" => Some(ReviewVerdict::AcceptedWithEdits),
        "rejected" => Some(ReviewVerdict::Rejected),
        _ => None,
    }
}

/// The signature of `opened_at` on `job`'s review form served to `user`:
/// good for that job and that reviewer only.
pub fn opened_at_signature(signer: &Signer, job: JobId, user: UserId, opened_at: i64) -> String {
    signer.sign(OPENED_AT_PURPOSE, &opened_at_message(job, user, opened_at))
}

fn opened_at_message(job: JobId, user: UserId, opened_at: i64) -> String {
    format!("{}:{}:{opened_at}", job.0, user.0)
}

/// Who signs: a session always has a user.
fn reviewer(access: &Access) -> UserId {
    access.actor.user.unwrap_or(UserId(0))
}

#[derive(Template)]
#[template(path = "review.html")]
struct ReviewPage<'a> {
    nonce: &'a str,
    me: &'a Me,
    id: i64,
    issue_ref: String,
    pr_url: Option<String>,
    /// "pull request", or "merge request" on GitLab: what the form says
    /// it does not touch (#562).
    request: &'static str,
    /// A shadow job (#699): no PR, the reviewer says whether they would
    /// merge its patch if it were one.
    shadow: bool,
    existing: Option<String>,
    opened_at: i64,
    opened_sig: String,
    error: Option<String>,
    /// The PR as it is now (#312): its latest review round's patch, or
    /// the patch of the job that opened it.
    patch: Option<PatchView>,
}

/// Who asks, and what the page needs to say it.
struct Viewer<'a> {
    auth: &'a Auth,
    access: &'a Access,
    nonce: &'a Nonce,
    me: &'a Me,
}

async fn reviewable(store: &Store, access: &Access, id: i64) -> Result<Job, WebError> {
    let job = job_for(store, access, id, RepoRole::Reviewer).await?;
    // A shadow job (#699) is graded as the PR it would have opened.
    if !matches!(job.outcome, Some(Outcome::PrOpened | Outcome::Shadowed)) {
        return Err(WebError::new(
            StatusCode::CONFLICT,
            format!("job {id} did not open a PR so there is nothing to review"),
        ));
    }
    if let Some(root) = job.review_of {
        return Err(WebError::new(
            StatusCode::CONFLICT,
            format!("Job #{id} is a review round: its PR is reviewed on"),
        )
        .with_link(review_href(root.0), format!("job #{}", root.0)));
    }
    Ok(job)
}

fn review_href(id: i64) -> String {
    format!("/jobs/{id}/review")
}

async fn page(
    store: &Store,
    viewer: &Viewer<'_>,
    job: &Job,
    opened_at: i64,
    error: Option<String>,
) -> WebResult {
    let existing = record(store, job).await?.review.map(|r| {
        format!(
            "{:?}, {} lines edited, {:.1} min",
            r.verdict, r.lines_edited, r.review_minutes
        )
    });
    let mut patch = None;
    for round in store.review_rounds_of(job.id).await?.iter().rev() {
        patch = super::patch::of(store, round.id).await?;
        if patch.is_some() {
            break;
        }
    }
    let patch = match patch {
        Some(p) => Some(p),
        None => super::patch::of(store, job.id).await?,
    };
    let status = if error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    let html = render(&ReviewPage {
        nonce: viewer.nonce.as_str(),
        me: viewer.me,
        id: job.id.0,
        issue_ref: job.issue_ref.clone(),
        pr_url: job.pr_url.clone().filter(|u| u.starts_with("https://")),
        request: request_word(job.pr_url.as_deref()),
        shadow: job.outcome == Some(Outcome::Shadowed),
        existing,
        opened_at,
        opened_sig: opened_at_signature(
            viewer.auth.signer(),
            job.id,
            reviewer(viewer.access),
            opened_at,
        ),
        error,
        patch,
    })?;
    Ok((status, html).into_response())
}

pub async fn form(
    TenantStore(store): TenantStore,
    Extension(auth): Extension<Auth>,
    Extension(nonce): Extension<Nonce>,
    Extension(access): Extension<Access>,
    Extension(me): Extension<Me>,
    Path(id): Path<i64>,
) -> WebResult {
    // A round's PR is reviewed on the job that opened it: go there (#563).
    if let Some(root) = job_for(&store, &access, id, RepoRole::Reviewer)
        .await?
        .review_of
    {
        return Ok(Redirect::to(&review_href(root.0)).into_response());
    }
    let job = reviewable(&store, &access, id).await?;
    let viewer = Viewer {
        auth: &auth,
        access: &access,
        nonce: &nonce,
        me: &me,
    };
    page(&store, &viewer, &job, now_ms(), None).await
}

/// The form's fields as text: a bad value is shown back, not a 400.
#[derive(Debug, Deserialize)]
pub struct ReviewForm {
    #[serde(default)]
    verdict: String,
    #[serde(default)]
    lines_edited: String,
    #[serde(default)]
    broke_tests: Option<String>,
    #[serde(default)]
    replace: Option<String>,
    #[serde(default)]
    opened_at: String,
    #[serde(default)]
    opened_sig: String,
    /// Why a rejected PR was rejected (#657), in the reviewer's words.
    #[serde(default)]
    rejection_note: String,
}

fn parse(form: &ReviewForm, now: i64) -> Result<Review, String> {
    let verdict = verdict(&form.verdict).ok_or("choose a verdict")?;
    let lines_edited = form
        .lines_edited
        .trim()
        .parse::<u32>()
        .map_err(|_| "lines edited must be an integer >= 0")?;
    let opened_at = form
        .opened_at
        .parse::<i64>()
        .map_err(|_| "missing page open timestamp; reload the page")?;
    Ok(Review {
        verdict,
        lines_edited,
        review_minutes: review_minutes(opened_at, now)?,
        broke_tests: form.broke_tests.is_some(),
    })
}

/// The page's CSP nonce and the signed-in person, in one extractor.
pub struct Drawn {
    nonce: Nonce,
    me: Me,
}

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Drawn {
    type Rejection = axum::extract::rejection::ExtensionRejection;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        let Extension(nonce) = Extension::<Nonce>::from_request_parts(parts, state).await?;
        let Extension(me) = Extension::<Me>::from_request_parts(parts, state).await?;
        Ok(Self { nonce, me })
    }
}

pub async fn submit(
    TenantStore(store): TenantStore,
    Extension(auth): Extension<Auth>,
    Drawn { nonce, me }: Drawn,
    Extension(access): Extension<Access>,
    Extension(admin): super::repo_admin::RepoAdminExt,
    Path(id): Path<i64>,
    Form(form): Form<ReviewForm>,
) -> WebResult {
    let job = reviewable(&store, &access, id).await?;
    let viewer = Viewer {
        auth: &auth,
        access: &access,
        nonce: &nonce,
        me: &me,
    };
    let now = now_ms();
    // Only a time this server signed for this job and this reviewer
    // counts; anything else starts the count again.
    let signed = form.opened_at.parse::<i64>().ok().filter(|t| {
        let message = opened_at_message(job.id, reviewer(&access), *t);
        auth.signer()
            .verify(OPENED_AT_PURPOSE, &message, &form.opened_sig)
    });
    let Some(opened_at) = signed else {
        let why = "invalid page open timestamp; reload the page and review again".to_owned();
        return page(&store, &viewer, &job, now, Some(why)).await;
    };
    let review = match parse(&form, now) {
        Ok(review) => review,
        Err(why) => return page(&store, &viewer, &job, opened_at, Some(why)).await,
    };
    match store
        .record_review(&job, review, form.replace.is_some(), &access.actor)
        .await
    {
        // An accepted review is not a merge: the memory of a merged PR is
        // recorded when the forge says it was merged (#456).
        Ok(_) => {
            if review.verdict == ReviewVerdict::Rejected {
                let sync = admin.as_ref().map(super::RepoAdmin::memory_sync);
                learn_rejection(&store, &job, &form.rejection_note, sync.as_ref(), &access).await;
            }
            Ok(Redirect::to(&format!("/jobs/{id}?done=reviewed")).into_response())
        }
        Err(StoreError::Conflict(_)) => {
            let why = "this PR already has a review; check \"replace existing review\" to update"
                .to_owned();
            page(&store, &viewer, &job, opened_at, Some(why)).await
        }
        Err(e) => Err(e.into()),
    }
}

/// Keeps what a rejected PR teaches (#657): the reviewer's reason and its
/// review rounds' notes. The review is recorded either way: a failure is
/// said in the log.
async fn learn_rejection(
    store: &Store,
    job: &Job,
    note: &str,
    sync: Option<&crate::memory_sync::MemorySync>,
    access: &Access,
) {
    let Some(pr_url) = job.pr_url.as_deref() else {
        return;
    };
    let learned =
        crate::memory_learn::rejected_pr_with(store, pr_url, Some(note), sync, &access.actor).await;
    match learned {
        Ok(Some(memory)) => {
            tracing::info!(
                job = job.id.0,
                memory = memory.id.0,
                "kept the rejected PR as a pitfall"
            )
        }
        Ok(None) => tracing::info!(job = job.id.0, "rejected without a reason: no pitfall kept"),
        Err(e) => {
            tracing::warn!(job = job.id.0, error = %e, "keeping the rejected PR as a pitfall")
        }
    }
}

/// What the job opened, as its forge calls it: GitLab's merge requests
/// are at `…/-/merge_requests/<n>`.
fn request_word(pr_url: Option<&str>) -> &'static str {
    if pr_url.is_some_and(|u| u.contains("/-/merge_requests/")) {
        "merge request"
    } else {
        "pull request"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_review_time_is_counted_from_the_page() {
        assert_eq!(review_minutes(0, 90_000), Ok(1.5));
        assert_eq!(review_minutes(1_000, 0), Ok(0.0));
        assert!(review_minutes(10_000, 0).is_err());
        assert!(review_minutes(0, REVIEW_MAX_AGE_MS + 1).is_err());
    }

    #[test]
    fn a_form_needs_a_verdict_and_whole_lines() {
        let form = |verdict: &str, lines: &str| ReviewForm {
            verdict: verdict.into(),
            lines_edited: lines.into(),
            broke_tests: None,
            replace: None,
            opened_at: "0".into(),
            opened_sig: String::new(),
            rejection_note: String::new(),
        };
        let review = parse(&form("accepted_with_edits", " 3 "), 120_000).unwrap();
        assert_eq!(
            (review.verdict, review.lines_edited, review.review_minutes),
            (ReviewVerdict::AcceptedWithEdits, 3, 2.0)
        );
        assert!(parse(&form("ok", "3"), 0).is_err());
        assert!(parse(&form("rejected", "-1"), 0).is_err());
    }
}

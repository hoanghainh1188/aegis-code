//! The internal API for connectors and services (ADR 0003 §4): under
//! `/api/v1`, every answer the same envelope, `{data, error, meta}`.
//!
//! Every route but `health` needs a service token and is rate limited
//! ([`crate::auth::api`]). A service sees and changes only the repos it has
//! a role in: a job of another repo is "not found". Writes are audited.
//!
//! `GET /api/v1/me` and `GET /api/v1/repos` say who the token is and the
//! repos it has a role in, for the developer client (#231). A person's
//! own token (`/me/tokens`) acts as them, with their roles.
//!
//! `POST /api/v1/jobs/{id}/review` (maintainer) queues the next review
//! round of the PR the job opened (#243), at most `[reviews] max_rounds`.
//!
//! `POST /api/v1/admin/pause` and `/resume` (admin only) pause and resume
//! every agent of the instance (#510, [`crate::pause_all`]).
//!
//! A repo's monthly budget (#31) is read at `GET /api/v1/repos/{id}/budget`
//! and its cap set with `PUT` (maintainer); a job asked for when it is
//! spent is refused with `409 budget_spent` and the reason.
//! A feature's own budget (#675) is read at
//! `GET /api/v1/jobs/{id}/epic-budget` and its ceiling set with `PUT`
//! (maintainer); its sub-jobs then wait while it is spent.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aegis_ledger::IssueId;
use aegis_lifecycle::CveTarget;
use aegis_store::{
    EpicBudget, GIT_SOURCE_PREFIX, Job, JobFilter, JobId, JobSource, JobStatus, MemoryId,
    MemoryKind, MemoryScope, NewJob, NewRepoMemory, Page, PageOf, RepoBudget, RepoId, RepoMemory,
    RepoRole, Run, SlaPriority, Store, StoreError,
};
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router, middleware};
use serde::{Deserialize, Deserializer, Serialize};
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

use crate::auth::{Access, Auth};

const MAX_BODY_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_LIMIT: u32 = 50;
const MAX_ISSUE_REF_LEN: usize = 256;

pub fn router(store: Store, auth: Auth) -> Router {
    router_with(store, auth, None)
}

/// [`router`] whose admin pages add and change repos with `repos` (#330).
pub fn router_with(store: Store, auth: Auth, repo_admin: Option<crate::web::RepoAdmin>) -> Router {
    // A merged PR's memory is extracted by its mode's Light model (#456).
    let modes = repo_admin.as_ref().map(crate::web::RepoAdmin::shared_modes);
    let github_app = repo_admin
        .as_ref()
        .and_then(crate::web::RepoAdmin::github_app);
    // A repo's runbooks and business rules synced on request (#660).
    let memory_sync = repo_admin.as_ref().map(crate::web::RepoAdmin::memory_sync);
    // Runtime/framework EOL reporting (#707).
    let eol_ctx: Option<(
        std::sync::Arc<aegis_lifecycle::Modes>,
        crate::eol::EolService,
    )> = repo_admin
        .as_ref()
        .map(|r| (r.shared_modes(), r.eol().clone()));
    // The repos' upgrade recipes, for campaigns (#757).
    let campaign_modes: crate::campaign_api::CampaignModes =
        eol_ctx.as_ref().map(|(modes, _)| modes.clone());
    let api = Router::new()
        .route("/api/v1/jobs", post(create_job).get(list_jobs))
        .route("/api/v1/repos/{id}/cve-jobs", post(create_cve_job))
        .route("/api/v1/repos/{id}/eol-upgrade", post(create_eol_upgrade))
        .route(
            "/api/v1/campaigns",
            post(crate::campaign_api::create).get(crate::campaign_api::list),
        )
        .route("/api/v1/campaigns/{id}", get(crate::campaign_api::show))
        .route(
            "/api/v1/campaigns/{id}/publish",
            post(crate::campaign_api::publish),
        )
        .route("/api/v1/jobs/{id}", get(job))
        .route("/api/v1/jobs/{id}/runs", get(list_runs))
        .route("/api/v1/jobs/{id}/cancel", post(cancel_job))
        .route("/api/v1/jobs/{id}/retry", post(retry_job))
        .route("/api/v1/jobs/{id}/review", post(review_job))
        .route("/api/v1/jobs/{id}/approve", post(approve_job))
        .route("/api/v1/jobs/{id}/revise", post(revise_job))
        .route(
            "/api/v1/jobs/{id}/epic-budget",
            get(epic_budget).put(set_epic_budget),
        )
        .route(
            "/api/v1/jobs/{id}/diagnosis/confirm",
            post(confirm_diagnosis),
        )
        .route(
            "/api/v1/admin/pause",
            get(crate::pause_all::show).post(crate::pause_all::pause),
        )
        .route("/api/v1/admin/resume", post(crate::pause_all::resume))
        .route("/api/v1/reports/pilot", get(pilot_report))
        .route("/api/v1/reports/eol", get(eol_report))
        .route("/api/v1/me", get(me))
        .route("/api/v1/repos", get(repos))
        .route(
            "/api/v1/repos/{id}/budget",
            get(repo_budget).put(set_repo_budget),
        )
        .route(
            "/api/v1/repos/{id}/memories",
            get(list_repo_memories).post(upsert_repo_memory),
        )
        .route(
            "/api/v1/repos/{id}/memories/{memory_id}",
            delete(delete_repo_memory),
        )
        .route("/api/v1/repos/{id}/memories/sync", post(sync_repo_memories))
        .layer(Extension(memory_sync))
        .layer(Extension(campaign_modes))
        .layer(Extension(eol_ctx))
        .route_layer(middleware::from_fn_with_state(
            auth.clone(),
            crate::auth::api::guard,
        ));
    Router::new()
        .route("/api/v1/health", get(health))
        .merge(api)
        .merge(crate::web::router(auth, repo_admin))
        .fallback(|| async { ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such route") })
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        // After the limit above: a delivery carries the whole issue and
        // has its own limit (#169).
        .nest_service(
            "/webhooks",
            crate::webhook::router(
                store.clone(),
                crate::webhook::WebhookConfig::from_env()
                    .with_modes(modes)
                    .with_github_app(github_app),
            ),
        )
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        // The path only: a query may hold an SSO code (`/auth/callback`).
        .layer(
            TraceLayer::new_for_http().make_span_with(|r: &axum::http::Request<_>| {
                tracing::info_span!("request", method = %r.method(), path = %r.uri().path())
            }),
        )
        .with_state(store)
}

#[derive(Debug, Serialize)]
struct Envelope<T> {
    data: Option<T>,
    error: Option<ErrorBody>,
    meta: Option<Meta>,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
}

#[derive(Debug, Serialize)]
struct Meta {
    limit: u32,
    /// Pass as `cursor` for the next page; absent on the last one.
    next_cursor: Option<i64>,
}

pub(crate) fn ok<T: Serialize>(status: StatusCode, data: T) -> Response {
    let body = Envelope {
        data: Some(data),
        error: None,
        meta: None,
    };
    (status, Json(body)).into_response()
}

fn page<T, V: Serialize>(items: PageOf<T>, limit: u32, view: impl Fn(T) -> V) -> Response {
    let meta = Meta {
        limit,
        next_cursor: items.next_page().and_then(Page::cursor),
    };
    let body = Envelope {
        data: Some(items.items.into_iter().map(view).collect::<Vec<_>>()),
        error: None,
        meta: Some(meta),
    };
    Json(body).into_response()
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", message)
    }

    fn job_not_found(id: i64) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("job {id} not found"),
        )
    }

    pub(crate) fn forbidden(repo: RepoId, needed: RepoRole) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            format!("needs the {} role in repo {}", needed.as_str(), repo.0),
        )
    }
}

/// Job `id` when `access` may do what `needed` allows in its repo; a job
/// of a repo it cannot see is not found.
async fn job_for(
    store: &Store,
    access: &Access,
    id: i64,
    needed: RepoRole,
) -> Result<Job, ApiError> {
    let job = store
        .job(JobId(id))
        .await?
        .filter(|j| access.can(j.repo_id, RepoRole::Viewer))
        .ok_or_else(|| ApiError::job_not_found(id))?;
    if !access.can(job.repo_id, needed) {
        return Err(ApiError::forbidden(job.repo_id, needed));
    }
    Ok(job)
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Envelope::<()> {
            data: None,
            error: Some(ErrorBody {
                code: self.code,
                message: self.message,
            }),
            meta: None,
        };
        (self.status, Json(body)).into_response()
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound(what) => Self::new(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("{what} not found"),
            ),
            StoreError::Conflict(why) => Self::new(StatusCode::CONFLICT, "conflict", why),
            StoreError::BudgetSpent(why) => Self::new(StatusCode::CONFLICT, "budget_spent", why),
            StoreError::Invalid { field, message } => Self::invalid(format!("{field}: {message}")),
            StoreError::Ledger(e) => Self::invalid(e.to_string()),
            // Database details stay in the log.
            other => {
                tracing::error!(error = %other, "store");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "internal error",
                )
            }
        }
    }
}

impl From<JsonRejection> for ApiError {
    fn from(e: JsonRejection) -> Self {
        Self::new(e.status(), "bad_request", e.body_text())
    }
}

impl From<QueryRejection> for ApiError {
    fn from(e: QueryRejection) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", e.body_text())
    }
}

impl From<PathRejection> for ApiError {
    fn from(e: PathRejection) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", e.body_text())
    }
}

pub(crate) type ApiResult = Result<Response, ApiError>;

#[derive(Debug, Serialize)]
struct JobView {
    id: i64,
    repo_id: i64,
    issue_ref: String,
    ledger_key: String,
    source: &'static str,
    priority: Option<&'static str>,
    sla_deadline: Option<String>,
    status: &'static str,
    outcome: Option<aegis_ledger::Outcome>,
    reason: Option<String>,
    pr_url: Option<String>,
    attempts: u32,
    retries: u32,
    cancel_requested: bool,
    retry_of: Option<i64>,
    review_of: Option<i64>,
    review_round: u32,
    /// A shadow job (#699): it writes nothing on the forge or the ticket.
    shadow: bool,
    locked_by: Option<String>,
    locked_until: Option<String>,
    run_after: String,
    created_at: String,
    updated_at: String,
}

impl From<Job> for JobView {
    fn from(j: Job) -> Self {
        Self {
            id: j.id.0,
            repo_id: j.repo_id.0,
            issue_ref: j.issue_ref,
            ledger_key: j.ledger_key.as_str().to_owned(),
            source: j.source.as_str(),
            priority: j.priority.map(SlaPriority::as_str),
            sla_deadline: j.sla_deadline.map(crate::when::rfc3339),
            status: j.status.as_str(),
            outcome: j.outcome,
            reason: j.reason,
            pr_url: j.pr_url,
            attempts: j.attempts,
            retries: j.retries,
            cancel_requested: j.cancel_requested,
            retry_of: j.retry_of.map(|r| r.0),
            review_of: j.review_of.map(|r| r.0),
            review_round: j.review_round,
            shadow: j.shadow,
            locked_by: j.locked_by,
            locked_until: j.locked_until.map(crate::when::rfc3339),
            run_after: crate::when::rfc3339(j.run_after),
            created_at: crate::when::rfc3339(j.created_at),
            updated_at: crate::when::rfc3339(j.updated_at),
        }
    }
}

#[derive(Debug, Serialize)]
struct RunView {
    id: i64,
    job_id: i64,
    attempt: u32,
    status: &'static str,
    error: Option<String>,
    started_at: String,
    ended_at: Option<String>,
}

impl From<Run> for RunView {
    fn from(r: Run) -> Self {
        Self {
            id: r.id.0,
            job_id: r.job_id.0,
            attempt: r.attempt,
            status: r.status.as_str(),
            error: r.error,
            started_at: crate::when::rfc3339(r.started_at),
            ended_at: r.ended_at.map(crate::when::rfc3339),
        }
    }
}

/// Who the token is (#231): what `aegis whoami` shows.
async fn me(Extension(access): Extension<Access>) -> ApiResult {
    Ok(ok(
        StatusCode::OK,
        serde_json::json!({
            "name": access.actor.name,
            "admin": access.is_admin(),
        }),
    ))
}

#[derive(Debug, Serialize)]
struct RepoView {
    id: i64,
    slug: String,
    url: String,
    default_branch: String,
    language: String,
    /// The caller's role in it.
    role: &'static str,
}

/// The repos the caller has a role in, with that role (#231), oldest
/// first: what `aegis repos` lists and `submit` resolves a slug with.
async fn repos(State(store): State<Store>, Extension(access): Extension<Access>) -> ApiResult {
    let mut out = Vec::new();
    let mut page = Some(Page::first(Page::MAX_LIMIT));
    while let Some(p) = page {
        let found = store.list_repos(p).await?;
        page = found.next_page();
        out.extend(found.items.into_iter().filter_map(|r| {
            Some(RepoView {
                role: access.role_name(r.id)?,
                id: r.id.0,
                slug: r.slug,
                url: r.url,
                default_branch: r.default_branch,
                language: r.language,
            })
        }));
    }
    Ok(ok(StatusCode::OK, out))
}

async fn health() -> Response {
    ok(StatusCode::OK, serde_json::json!({ "status": "ok" }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateJob {
    repo_id: i64,
    issue_ref: String,
    source: String,
    /// By default derived from `issue_ref` and the time.
    #[serde(default)]
    ledger_key: Option<String>,
}

async fn create_job(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    body: Result<Json<CreateJob>, JsonRejection>,
) -> ApiResult {
    let Json(body) = body?;
    let repo_id = RepoId(body.repo_id);
    if !access.can(repo_id, RepoRole::Maintainer) {
        return Err(ApiError::forbidden(repo_id, RepoRole::Maintainer));
    }
    // `"source": "repo"` (#570): the issue's number on the repo's own forge,
    // completed as the jobs page completes it.
    let (source, issue_ref) = if body.source == crate::repo_issue::REPO_SOURCE {
        let repo = store.repo(repo_id).await?.ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("repo {}", repo_id.0),
            )
        })?;
        crate::repo_issue::resolve(&repo, &body.source, &body.issue_ref)
            .map_err(ApiError::invalid)?
    } else {
        (body.source.clone(), body.issue_ref.clone())
    };
    let new = new_job(repo_id, &issue_ref, &source, body.ledger_key).map_err(ApiError::invalid)?;
    let job = store.create_job_by(&new, &access.actor).await?;
    Ok(ok(StatusCode::CREATED, JobView::from(job)))
}

/// The job a client asks for, checked as the API and the pages both check
/// it (#309): an issue ref of 1 to 256 bytes, a known source that is not a
/// review round, a valid ledger key. `Err` says which field is wrong.
pub(crate) fn new_job(
    repo_id: RepoId,
    issue_ref: &str,
    source: &str,
    ledger_key: Option<String>,
) -> Result<NewJob, String> {
    let issue_ref = issue_ref.trim();
    if issue_ref.is_empty() || issue_ref.len() > MAX_ISSUE_REF_LEN {
        return Err(format!("issue_ref: 1 to {MAX_ISSUE_REF_LEN} bytes"));
    }
    let source = JobSource::parse(source).ok_or_else(|| format!("source: unknown `{source}`"))?;
    if source == JobSource::Review {
        return Err("source: a review round is asked for at POST /api/v1/jobs/{id}/review".into());
    }
    if source == JobSource::Cve {
        return Err(
            "source: a CVE job is asked for at POST /api/v1/repos/{id}/cve-jobs, which checks \
             its target"
                .into(),
        );
    }
    if source == JobSource::Apm {
        return Err(
            "source: an `apm` job diagnoses an error spike the platform found itself (#706); \
             it is not asked for"
                .into(),
        );
    }
    let key = ledger_key.unwrap_or_else(|| default_ledger_key(issue_ref));
    let ledger_key = IssueId::parse(key).map_err(|e| e.to_string())?;
    Ok(NewJob {
        repo_id,
        issue_ref: issue_ref.to_owned(),
        ledger_key,
        source,
        priority: None,
        sla_deadline: None,
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateCveJob {
    pub(crate) package: String,
    pub(crate) version: String,
    pub(crate) advisory: String,
}

/// A CVE job (#502, ADR 0015) of `repo_id`: its target checked as `aegis
/// cve` checks it, and kept as the job's `issue_ref`.
pub(crate) fn cve_job(repo_id: RepoId, target: &CreateCveJob) -> Result<NewJob, String> {
    let target = CveTarget {
        package: target.package.trim().to_owned(),
        version: target.version.trim().to_owned(),
        advisory: target.advisory.trim().to_owned(),
    };
    target.check()?;
    let issue_ref = target.to_ref();
    let ledger_key = IssueId::parse(default_ledger_key(&issue_ref)).map_err(|e| e.to_string())?;
    Ok(NewJob {
        repo_id,
        issue_ref,
        ledger_key,
        source: JobSource::Cve,
        priority: None,
        sla_deadline: None,
    })
}

async fn create_cve_job(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<CreateCveJob>, JsonRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Json(body) = body?;
    let repo_id = RepoId(id);
    if !access.can(repo_id, RepoRole::Maintainer) {
        return Err(ApiError::forbidden(repo_id, RepoRole::Maintainer));
    }
    let new = cve_job(repo_id, &body).map_err(ApiError::invalid)?;
    let job = store.create_job_by(&new, &access.actor).await?;
    Ok(ok(StatusCode::CREATED, JobView::from(job)))
}

async fn eol_report(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    Extension(eol_ctx): Extension<
        Option<(
            std::sync::Arc<aegis_lifecycle::Modes>,
            crate::eol::EolService,
        )>,
    >,
) -> ApiResult {
    let Some((modes, service)) = eol_ctx else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "modes_unavailable",
            "EOL reporting needs the server's mode configuration",
        ));
    };
    let visible = access.visible();
    let report = service.report(&store, &modes, visible.as_deref()).await?;
    Ok(ok(StatusCode::OK, report))
}

async fn create_eol_upgrade(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    Extension(eol_ctx): Extension<
        Option<(
            std::sync::Arc<aegis_lifecycle::Modes>,
            crate::eol::EolService,
        )>,
    >,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<crate::eol::EolUpgradeRequest>, JsonRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Json(body) = body?;
    let repo_id = RepoId(id);
    if !access.can(repo_id, RepoRole::Maintainer) {
        return Err(ApiError::forbidden(repo_id, RepoRole::Maintainer));
    }
    let modes = eol_ctx.as_ref().map(|(modes, _)| modes.as_ref());
    let new = crate::eol::eol_upgrade_job(&store, modes, repo_id, &body)
        .await
        .map_err(|e| match e {
            crate::eol::EolJobError::Refused(why) => ApiError::invalid(why),
            crate::eol::EolJobError::Store(e) => ApiError::from(e),
        })?;
    let job = store.create_job_by(&new, &access.actor).await?;
    Ok(ok(StatusCode::CREATED, JobView::from(job)))
}

/// `owner/repo#12` → `owner-repo-12-<ms>`: a ledger of its own for each
/// job, even of the same issue.
pub(crate) fn default_ledger_key(issue_ref: &str) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let stem: String = issue_ref
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(100)
        .collect();
    format!("{}-{millis}", stem.trim_matches('-'))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListJobs {
    repo_id: Option<i64>,
    status: Option<String>,
    limit: Option<u32>,
    cursor: Option<i64>,
}

fn page_of(limit: Option<u32>, cursor: Option<i64>) -> Page {
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    match cursor {
        Some(c) => Page::after(c, limit),
        None => Page::first(limit),
    }
}

#[derive(Debug, Deserialize)]
struct PilotParams {
    repo_id: Option<i64>,
    since: Option<String>,
    until: Option<String>,
}

/// The pilot's report (#700) of a repo, or of every repo the caller sees:
/// its figures, and the same as Markdown and CSV for `aegis report`.
async fn pilot_report(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    query: Result<Query<PilotParams>, QueryRejection>,
) -> ApiResult {
    let Query(q) = query?;
    let today = time::OffsetDateTime::now_utc().date();
    let query = crate::pilot_report::PilotQuery::parse(
        q.repo_id,
        q.since.as_deref(),
        q.until.as_deref(),
        today,
    )
    .map_err(ApiError::invalid)?;
    let within = access.visible();
    let report = crate::pilot_report::pilot_report(&store, within.as_deref(), &query).await?;
    let body = serde_json::json!({
        "markdown": report.markdown(),
        "csv": report.csv(),
        "report": report,
    });
    Ok(ok(StatusCode::OK, body))
}

async fn list_jobs(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    query: Result<Query<ListJobs>, QueryRejection>,
) -> ApiResult {
    let Query(q) = query?;
    let status = q
        .status
        .as_deref()
        .map(|s| {
            JobStatus::parse(s).ok_or_else(|| ApiError::invalid(format!("status: unknown `{s}`")))
        })
        .transpose()?;
    let filter = JobFilter {
        repo_id: q.repo_id.map(RepoId),
        status,
    };
    let p = page_of(q.limit, q.cursor);
    let jobs = store
        .list_jobs_in(&filter, access.visible().as_deref(), p)
        .await?;
    Ok(page(jobs, p.limit(), JobView::from))
}

async fn job(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let job = job_for(&store, &access, id, RepoRole::Viewer).await?;
    Ok(ok(StatusCode::OK, JobView::from(job)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListRuns {
    limit: Option<u32>,
    cursor: Option<i64>,
}

async fn list_runs(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
    query: Result<Query<ListRuns>, QueryRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Query(q) = query?;
    job_for(&store, &access, id, RepoRole::Viewer).await?;
    let p = page_of(q.limit, q.cursor);
    let runs = store.list_runs(JobId(id), p).await?;
    Ok(page(runs, p.limit(), RunView::from))
}

async fn cancel_job(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    job_for(&store, &access, id, RepoRole::Maintainer).await?;
    let job = store.request_cancel_by(JobId(id), &access.actor).await?;
    // A running job stops when its worker next renews the lease.
    let status = if job.status == JobStatus::Cancelled {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok(ok(status, JobView::from(job)))
}

async fn retry_job(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    job_for(&store, &access, id, RepoRole::Maintainer).await?;
    let job = store.retry_job_by(JobId(id), &access.actor).await?;
    Ok(ok(StatusCode::CREATED, JobView::from(job)))
}

/// The next review round (#243) of the PR job `id` opened, or the PR a
/// review round of it works on.
async fn review_job(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    job_for(&store, &access, id, RepoRole::Maintainer).await?;
    let job = store.review_job_by(JobId(id), &access.actor).await?;
    Ok(ok(StatusCode::CREATED, JobView::from(job)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveQuery {
    /// `integration_pr` or `stacked_prs`; the plan's recommendation when
    /// absent.
    mode: Option<String>,
}

/// Approves the plan job `id` waits with (#675, #677, ADR 0019), to be
/// delivered as `?mode=` or as the plan recommends; the job keeps waiting,
/// approved, for its sub-jobs (#678). A maintainer's call, as it will
/// spend the repo's budget; 409 when the job does not wait for approval or
/// is approved already, 422 for an unknown mode.
async fn approve_job(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
    query: Result<Query<ApproveQuery>, QueryRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Query(query) = query?;
    job_for(&store, &access, id, RepoRole::Maintainer).await?;
    let mode = query
        .mode
        .as_deref()
        .map(crate::feature_gate::parse_mode)
        .transpose()
        .map_err(ApiError::invalid)?;
    let job = crate::feature_gate::approve(&store, JobId(id), mode, &access.actor).await?;
    Ok(ok(StatusCode::OK, JobView::from(job)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviseJob {
    feedback: String,
}

/// Sends the plan job `id` waits with back for a revision (#677), with
/// `feedback`: the job is queued again to plan anew, up to the repo's
/// `[feature_lane] max_revisions`. For maintainers; 409 when the job does
/// not wait for approval, is approved or reached the cap, 422 for empty
/// feedback.
async fn revise_job(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<ReviseJob>, JsonRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Json(body) = body?;
    let job = job_for(&store, &access, id, RepoRole::Maintainer).await?;
    let repo = store
        .repo(job.repo_id)
        .await?
        .ok_or_else(|| ApiError::invalid("the job's repo is gone"))?;
    let cap = crate::feature_gate::max_revisions(&repo.config);
    let (job, _) = store
        .revise_job_by(job.id, &body.feedback, cap, &access.actor)
        .await?;
    Ok(ok(StatusCode::OK, JobView::from(job)))
}

/// Confirms the diagnosis job `id` wrote back to its ticket (#657): kept
/// as a `confirmed_diagnosis` memory of its repo. 201 with the memory; 409
/// when the job wrote no diagnosis.
async fn confirm_diagnosis(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    Extension(sync): Extension<Option<crate::memory_sync::MemorySync>>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let job = job_for(&store, &access, id, RepoRole::Reviewer).await?;
    match crate::memory_learn::confirmed_diagnosis_with(&store, &job, sync.as_ref(), &access.actor)
        .await?
    {
        Some(memory) => Ok(ok(StatusCode::CREATED, MemoryView::from(memory))),
        None => Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            format!("job {id} wrote no diagnosis back to its ticket: there is nothing to confirm"),
        )),
    }
}

#[derive(Debug, Serialize)]
struct BudgetView {
    repo_id: i64,
    slug: String,
    /// `null`: no monthly cap.
    monthly_usd: Option<f64>,
    spent_usd: f64,
    left_usd: Option<f64>,
    /// `unlimited`, `ok`, `warn` or `spent`: no new job runs.
    state: &'static str,
    time_zone: String,
    warn_ratio: f64,
    /// A repo with less than this left is spent: one job's cap.
    job_reserve_usd: f64,
}

impl BudgetView {
    fn new(store: &Store, b: RepoBudget) -> Self {
        let rules = store.budget_rules();
        Self {
            repo_id: b.repo_id.0,
            state: b.state(rules).as_str(),
            left_usd: b.left_usd(),
            slug: b.slug,
            monthly_usd: b.monthly_usd,
            spent_usd: b.spent_usd,
            time_zone: rules.time_zone.clone(),
            warn_ratio: rules.warn_ratio,
            job_reserve_usd: rules.job_reserve_usd,
        }
    }
}

/// Repo `id` when `access` may do what `needed` allows in it; a repo it
/// cannot see is not found.
fn repo_for(access: &Access, id: i64, needed: RepoRole) -> Result<RepoId, ApiError> {
    let repo = RepoId(id);
    if !access.can(repo, RepoRole::Viewer) {
        return Err(repo_not_found(id));
    }
    if !access.can(repo, needed) {
        return Err(ApiError::forbidden(repo, needed));
    }
    Ok(repo)
}

fn repo_not_found(id: i64) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        format!("repo {id} not found"),
    )
}

async fn repo_budget(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let repo = repo_for(&access, id, RepoRole::Viewer)?;
    let budget = store
        .repo_budget(repo)
        .await?
        .ok_or_else(|| repo_not_found(id))?;
    Ok(ok(StatusCode::OK, BudgetView::new(&store, budget)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetBudget {
    /// Required; `null` removes the cap.
    #[serde(default, deserialize_with = "present")]
    monthly_usd: Option<Option<f64>>,
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<f64>>, D::Error> {
    Option::<f64>::deserialize(d).map(Some)
}

async fn set_repo_budget(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<SetBudget>, JsonRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Json(body) = body?;
    let repo = repo_for(&access, id, RepoRole::Maintainer)?;
    let monthly_usd = body
        .monthly_usd
        .ok_or_else(|| ApiError::invalid("monthly_usd: required, `null` for no cap"))?;
    let budget = store
        .set_monthly_budget_by(repo, monthly_usd, &access.actor)
        .await?;
    Ok(ok(StatusCode::OK, BudgetView::new(&store, budget)))
}

/// A feature's own budget (#675): the ceiling over what the job that
/// planned it and its sub-jobs spend.
#[derive(Debug, Serialize)]
struct EpicBudgetView {
    job_id: i64,
    /// `null`: no ceiling of its own.
    ceiling_usd: Option<f64>,
    spent_usd: f64,
    left_usd: Option<f64>,
    /// `unlimited`, `ok`, `warn` or `spent`: no more sub-job runs.
    state: &'static str,
    /// A feature with less than this left is spent: one job's cap.
    job_reserve_usd: f64,
}

impl EpicBudgetView {
    fn new(store: &Store, b: EpicBudget) -> Self {
        let rules = store.budget_rules();
        Self {
            job_id: b.parent.0,
            state: b.state(rules).as_str(),
            left_usd: b.left_usd(),
            ceiling_usd: b.ceiling_usd,
            spent_usd: b.spent_usd,
            job_reserve_usd: rules.job_reserve_usd,
        }
    }
}

async fn epic_budget(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    job_for(&store, &access, id, RepoRole::Viewer).await?;
    let budget = store.epic_budget(JobId(id)).await?;
    Ok(ok(StatusCode::OK, EpicBudgetView::new(&store, budget)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetEpicBudget {
    /// Required; `null` removes the ceiling.
    #[serde(default, deserialize_with = "present")]
    ceiling_usd: Option<Option<f64>>,
}

/// Sets the ceiling of the feature job `id` planned, for the repo's
/// maintainers; 400 for a sub-job.
async fn set_epic_budget(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<SetEpicBudget>, JsonRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Json(body) = body?;
    job_for(&store, &access, id, RepoRole::Maintainer).await?;
    let ceiling_usd = body
        .ceiling_usd
        .ok_or_else(|| ApiError::invalid("ceiling_usd: required, `null` for no ceiling"))?;
    let budget = store
        .set_epic_budget_by(JobId(id), ceiling_usd, &access.actor)
        .await?;
    Ok(ok(StatusCode::OK, EpicBudgetView::new(&store, budget)))
}

#[derive(Debug, Serialize)]
struct MemoryView {
    id: i64,
    repo_id: i64,
    kind: &'static str,
    source_ref: String,
    title: String,
    summary: String,
    paths: Vec<String>,
    keywords: String,
    job_id: Option<i64>,
    scope: &'static str,
    created_at: String,
    updated_at: String,
}

impl From<RepoMemory> for MemoryView {
    fn from(m: RepoMemory) -> Self {
        Self {
            id: m.id.0,
            repo_id: m.repo_id.0,
            kind: m.kind.as_str(),
            source_ref: m.source_ref,
            title: m.title,
            summary: m.summary,
            paths: m.paths,
            keywords: m.keywords,
            job_id: m.job_id.map(|j| j.0),
            scope: m.scope.as_str(),
            created_at: crate::when::rfc3339(m.created_at),
            updated_at: crate::when::rfc3339(m.updated_at),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListMemories {
    kind: Option<String>,
    limit: Option<u32>,
    cursor: Option<i64>,
}

async fn list_repo_memories(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
    query: Result<Query<ListMemories>, QueryRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Query(q) = query?;
    let repo = repo_for(&access, id, RepoRole::Viewer)?;
    let kind = match q.kind.as_deref() {
        Some(raw) => Some(MemoryKind::parse(raw).ok_or_else(|| {
            ApiError::invalid(format!(
                "kind: unknown `{raw}`, expected one of {}",
                MemoryKind::names()
            ))
        })?),
        None => None,
    };
    let p = page_of(q.limit, q.cursor);
    let memories = store.list_repo_memories(repo, kind, p).await?;
    Ok(page(memories, p.limit(), MemoryView::from))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpsertMemory {
    kind: String,
    source_ref: String,
    title: String,
    summary: String,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    keywords: String,
    #[serde(default)]
    job_id: Option<i64>,
    /// `repo` or `tenant` (#596); left out, a new memory is `repo` and an
    /// existing one keeps its scope.
    #[serde(default)]
    scope: Option<String>,
}

/// A memory shared with the tenant reaches every repo of it: only the
/// tenant's admin (or the platform's) shares one, changes one or deletes
/// one (#596).
fn shares(access: &Access, repo: RepoId) -> Result<(), ApiError> {
    if access.administers(repo) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "forbidden",
        "a memory shared with the tenant takes an admin of the tenant".to_owned(),
    ))
}

async fn upsert_repo_memory(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<UpsertMemory>, JsonRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let Json(body) = body?;
    let repo = repo_for(&access, id, RepoRole::Maintainer)?;
    let kind = MemoryKind::parse(body.kind.trim()).ok_or_else(|| {
        ApiError::invalid(format!(
            "kind: unknown `{}`, expected one of {}",
            body.kind,
            MemoryKind::names()
        ))
    })?;
    let scope = match body.scope.as_deref().map(str::trim) {
        Some(raw) => Some(MemoryScope::parse(raw).ok_or_else(|| {
            ApiError::invalid(format!("scope: unknown `{raw}`, expected repo or tenant"))
        })?),
        None => None,
    };
    // Synced from the repo's main branch only (#660).
    if body.source_ref.trim().starts_with(GIT_SOURCE_PREFIX) {
        return Err(ApiError::invalid(format!(
            "source_ref: `{GIT_SOURCE_PREFIX}` memories come from the repo's `[memory_sources]` \
             on its main branch; change the file there, or sync with POST \
             /api/v1/repos/{id}/memories/sync"
        )));
    }
    let existing = store
        .repo_memory_scope_of(repo, kind, &body.source_ref)
        .await?;
    if scope == Some(MemoryScope::Tenant) || existing == Some(MemoryScope::Tenant) {
        shares(&access, repo)?;
    }
    let saved = store
        .upsert_repo_memory_by(
            &NewRepoMemory {
                repo_id: repo,
                kind,
                source_ref: body.source_ref,
                title: body.title,
                summary: body.summary,
                paths: body.paths,
                keywords: body.keywords,
                job_id: body.job_id.map(JobId),
                scope,
            },
            &access.actor,
        )
        .await?;
    Ok(ok(StatusCode::CREATED, MemoryView::from(saved)))
}

#[derive(Debug, Serialize)]
struct SyncView {
    added: usize,
    updated: usize,
    unchanged: usize,
    removed: usize,
}

/// Syncs the repo's runbooks and business rules with its main branch now
/// (#660): its maintainers, who could write those memories anyway.
async fn sync_repo_memories(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    Extension(sync): Extension<Option<crate::memory_sync::MemorySync>>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let repo_id = repo_for(&access, id, RepoRole::Maintainer)?;
    let Some(sync) = sync else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "this server reads no modes, so it cannot read the repo",
        ));
    };
    let repo = store
        .repo(repo_id)
        .await?
        .ok_or_else(|| repo_not_found(id))?;
    let done = sync
        .sync(&store, &repo, &access.actor)
        .await
        .map_err(|why| {
            tracing::warn!(repo = %repo.slug, error = %why, "memory sync failed");
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "sync_failed",
                format!("the repo's main branch could not be read: {why}"),
            )
        })?;
    Ok(ok(
        StatusCode::OK,
        SyncView {
            added: done.added,
            updated: done.updated,
            unchanged: done.unchanged,
            removed: done.removed,
        },
    ))
}

async fn delete_repo_memory(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    path: Result<Path<(i64, i64)>, PathRejection>,
) -> ApiResult {
    let Path((id, memory_id)) = path?;
    let repo = repo_for(&access, id, RepoRole::Maintainer)?;
    if store.repo_memory_scope(repo, MemoryId(memory_id)).await? == Some(MemoryScope::Tenant) {
        shares(&access, repo)?;
    }
    let deleted = store
        .delete_repo_memory_by(repo, MemoryId(memory_id), &access.actor)
        .await?;
    if !deleted {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("memory {memory_id} not found"),
        ));
    }
    Ok(ok(
        StatusCode::OK,
        serde_json::json!({ "deleted": true, "id": memory_id }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_ledger_key_is_a_valid_id() {
        let key = default_ledger_key("typst/typst#6123");
        assert!(key.starts_with("typst-typst-6123-"), "{key}");
        IssueId::parse(key).unwrap();
        IssueId::parse(default_ledger_key(&"é#".repeat(200))).unwrap();
    }
}

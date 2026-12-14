//! What the API and the pages share (#831): the envelope every API answer
//! has, its error, and the checks of a job a client asks for.

use std::time::{SystemTime, UNIX_EPOCH};

use aegis_ledger::IssueId;
use aegis_lifecycle::CveTarget;
use aegis_store::{JobSource, NewJob, Page, PageOf, RepoId, RepoRole, StoreError};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

const MAX_ISSUE_REF_LEN: usize = 256;

#[derive(Debug, Serialize)]
pub struct Envelope<T> {
    pub data: Option<T>,
    pub error: Option<ErrorBody>,
    pub meta: Option<Meta>,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Meta {
    pub limit: u32,
    /// Pass as `cursor` for the next page; absent on the last one.
    pub next_cursor: Option<i64>,
}

pub fn ok<T: Serialize>(status: StatusCode, data: T) -> Response {
    let body = Envelope {
        data: Some(data),
        error: None,
        meta: None,
    };
    (status, Json(body)).into_response()
}

pub fn page<T, V: Serialize>(items: PageOf<T>, limit: u32, view: impl Fn(T) -> V) -> Response {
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
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", message)
    }

    pub fn job_not_found(id: i64) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("job {id} not found"),
        )
    }

    pub fn forbidden(repo: RepoId, needed: RepoRole) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            format!("needs the {} role in repo {}", needed.as_str(), repo.0),
        )
    }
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

pub type ApiResult = Result<Response, ApiError>;

/// The job a client asks for, checked as the API and the pages both check
/// it (#309): an issue ref of 1 to 256 bytes, a known source that is not a
/// review round, a valid ledger key. `Err` says which field is wrong.
pub fn new_job(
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
pub struct CreateCveJob {
    pub package: String,
    pub version: String,
    pub advisory: String,
}

/// A CVE job (#502, ADR 0015) of `repo_id`: its target checked as `aegis
/// cve` checks it, and kept as the job's `issue_ref`.
pub fn cve_job(repo_id: RepoId, target: &CreateCveJob) -> Result<NewJob, String> {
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

/// `owner/repo#12` → `owner-repo-12-<ms>`: a ledger of its own for each
/// job, even of the same issue.
pub fn default_ledger_key(issue_ref: &str) -> String {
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

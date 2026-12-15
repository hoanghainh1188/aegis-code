//! The job queue (ADR 0003 §3, #23). A worker claims the next queued job
//! (`claim.rs`: by SLA level and then the oldest, #524, within the
//! worker's `max_workers` and the repo's and tenant's
//! `max_concurrent_jobs`), and holds a lease on it that it renews while
//! the job runs. Every write to a running job is conditioned on that
//! lease: a worker that lost it (expired, reclaimed) can no longer end it.

use std::time::Duration;

use aegis_ledger::{IssueId, Outcome};

use crate::audit::{self, Target};
use crate::budget;
use crate::jobs::{JobRow, live};
use crate::tx;
use crate::types::outcome_str;
use crate::{Actor, Job, JobId, JobStatus, Run, RunStatus, Store, StoreError};

/// Rows one reclaim handles; the rest wait for the next one.
const RECLAIM_BATCH: i64 = 100;

/// A queued job waiting this long is claimed as if one SLA level higher
/// (#524), unless the server sets its own (`[worker] sla_aging_s`).
pub const DEFAULT_SLA_AGING: Duration = Duration::from_secs(3600);

/// A claimed job and the run that just started for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub job: Job,
    pub run: Run,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lease {
    Held {
        cancel_requested: bool,
    },
    /// Expired and reclaimed, or the job is no longer running.
    Lost,
}

/// How a claimed run ends, and what becomes of its job.
#[derive(Debug, Clone, PartialEq)]
pub enum AttemptEnd {
    /// The agent's result: a PR or a stop. Never retried. `patch`: what
    /// the PR holds, kept with the job (#312).
    Done {
        outcome: Outcome,
        reason: Option<String>,
        pr_url: Option<String>,
        patch: Option<Patch>,
        /// The diagnosis written back to the ticket (#451), for a job that
        /// ended `diagnosed`; capped at [`MAX_DIAGNOSIS_CHARS`].
        diagnosis: Option<String>,
    },
    Cancelled {
        reason: String,
    },
    /// Not retried: retries spent, or a failure no retry can fix.
    Failed {
        error: String,
    },
    /// An infrastructure failure: queued again after `after`.
    Retry {
        error: String,
        after: Duration,
    },
    /// Cut short by a shutdown: the run is interrupted, the job queued
    /// again at once, with no retry spent.
    Released,
}

/// The patch a job's PR holds (#312): the diff the gate checked, as
/// `git diff` shows it, redacted, `truncated` when it was cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    pub diff: String,
    pub truncated: bool,
}

/// The most of a patch kept: a page shows it whole.
pub const MAX_PATCH_BYTES: usize = 1 << 20;

/// The most of a diagnosis kept, as the table allows.
pub const MAX_DIAGNOSIS_CHARS: usize = 20_000;

impl Patch {
    /// At most [`MAX_PATCH_BYTES`], cut at the end of a line.
    pub fn capped(&self) -> Patch {
        if self.diff.len() <= MAX_PATCH_BYTES {
            return self.clone();
        }
        let mut cut = MAX_PATCH_BYTES;
        while !self.diff.is_char_boundary(cut) {
            cut -= 1;
        }
        let end = self.diff[..cut].rfind('\n').map_or(cut, |i| i + 1);
        Patch {
            diff: self.diff[..end].to_owned(),
            truncated: true,
        }
    }
}

impl Store {
    /// Queued jobs are claimed one SLA level higher for each `aging` they
    /// have waited (#524); at least a second.
    pub fn with_sla_aging(self, aging: Duration) -> Self {
        Self {
            sla_aging: aging.max(Duration::from_secs(1)),
            ..self
        }
    }

    /// The diagnosis `job` wrote back to its ticket (#451), if it ended
    /// `diagnosed`.
    pub async fn diagnosis(&self, job: JobId) -> Result<Option<String>, StoreError> {
        Ok(
            sqlx::query_scalar!("SELECT report FROM job_diagnoses WHERE job_id = $1", job.0)
                .fetch_optional(&mut *self.db().await?)
                .await?,
        )
    }

    /// The patch kept with `job`, if its PR was opened with one.
    pub async fn patch(&self, job: JobId) -> Result<Option<Patch>, StoreError> {
        let row = sqlx::query!(
            "SELECT diff, truncated FROM job_patches WHERE job_id = $1",
            job.0
        )
        .fetch_optional(&mut *self.db().await?)
        .await?;
        Ok(row.map(|r| Patch {
            diff: r.diff,
            truncated: r.truncated,
        }))
    }
}

impl AttemptEnd {
    fn run_status(&self) -> RunStatus {
        match self {
            Self::Done { .. } | Self::Cancelled { .. } => RunStatus::Finished,
            Self::Failed { .. } | Self::Retry { .. } => RunStatus::Failed,
            Self::Released => RunStatus::Interrupted,
        }
    }

    fn job_status(&self) -> JobStatus {
        match self {
            Self::Done { .. } => JobStatus::Done,
            Self::Cancelled { .. } => JobStatus::Cancelled,
            Self::Failed { .. } => JobStatus::Failed,
            Self::Retry { .. } | Self::Released => JobStatus::Queued,
        }
    }

    fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { error } | Self::Retry { error, .. } => Some(error),
            Self::Done { .. } | Self::Cancelled { .. } | Self::Released => None,
        }
    }

    fn reason(&self) -> Option<&str> {
        match self {
            Self::Done { reason, .. } => reason.as_deref(),
            Self::Cancelled { reason } => Some(reason),
            Self::Failed { error } | Self::Retry { error, .. } => Some(error),
            Self::Released => Some("released at shutdown; queued again"),
        }
    }
}

pub(crate) fn secs(d: Duration) -> f64 {
    d.as_secs_f64()
}

impl Store {
    /// Extends the lease by `lease` from now, and says whether a cancel
    /// was asked for.
    pub async fn renew_lease(
        &self,
        job: JobId,
        worker: &str,
        lease: Duration,
    ) -> Result<Lease, StoreError> {
        let cancel = sqlx::query_scalar!(
            "UPDATE jobs SET locked_until = now() + make_interval(secs => $3)
             WHERE id = $1 AND locked_by = $2 AND status = 'running'
             RETURNING cancel_requested",
            job.0,
            worker,
            secs(lease),
        )
        .fetch_optional(&mut *self.db().await?)
        .await?;
        Ok(match cancel {
            Some(cancel_requested) => Lease::Held { cancel_requested },
            None => Lease::Lost,
        })
    }

    /// Ends the claimed run and moves its job on. `Conflict` when `worker`
    /// no longer holds the lease or the run has already ended.
    pub async fn finish_attempt(
        &self,
        run: &Run,
        worker: &str,
        end: &AttemptEnd,
    ) -> Result<Job, StoreError> {
        let mut tx = self.begin().await?;
        let work = async {
            let held = sqlx::query_scalar!(
                "SELECT id FROM jobs WHERE id = $1 AND locked_by = $2 AND status = 'running'
                 FOR UPDATE",
                run.job_id.0,
                worker,
            )
            .fetch_optional(&mut *tx)
            .await?;
            if held.is_none() {
                return Err(StoreError::Conflict(format!(
                    "job {} is not leased to {worker}",
                    run.job_id.0
                )));
            }
            let ended = sqlx::query!(
                "UPDATE runs SET status = $3, error = $4, ended_at = now()
                 WHERE id = $1 AND job_id = $2 AND status = 'running'",
                run.id.0,
                run.job_id.0,
                end.run_status().as_str(),
                end.error(),
            )
            .execute(&mut *tx)
            .await?;
            if ended.rows_affected() == 0 {
                return Err(StoreError::Conflict(format!(
                    "run {} is not running",
                    run.id.0
                )));
            }
            let (outcome, pr_url) = match end {
                AttemptEnd::Done {
                    outcome, pr_url, ..
                } => (Some(outcome_str(*outcome)), pr_url.as_deref()),
                _ => (None, None),
            };
            if let AttemptEnd::Done {
                patch: Some(patch), ..
            } = end
            {
                let diff = patch.capped();
                sqlx::query!(
                    "INSERT INTO job_patches (job_id, diff, truncated) VALUES ($1, $2, $3)
                     ON CONFLICT (job_id) DO UPDATE
                     SET diff = EXCLUDED.diff, truncated = EXCLUDED.truncated, recorded_at = now()",
                    run.job_id.0,
                    diff.diff,
                    diff.truncated,
                )
                .execute(&mut *tx)
                .await?;
            }
            if let AttemptEnd::Done {
                diagnosis: Some(report),
                ..
            } = end
            {
                let report: String = report.chars().take(MAX_DIAGNOSIS_CHARS).collect();
                sqlx::query!(
                    "INSERT INTO job_diagnoses (job_id, report) VALUES ($1, $2)
                     ON CONFLICT (job_id) DO UPDATE SET report = EXCLUDED.report",
                    run.job_id.0,
                    report,
                )
                .execute(&mut *tx)
                .await?;
            }
            let (retried, delay) = match end {
                AttemptEnd::Retry { after, .. } => (1, Some(secs(*after))),
                AttemptEnd::Released => (0, Some(0.0)),
                _ => (0, None),
            };
            let row = sqlx::query_as!(
                JobRow,
                "UPDATE jobs SET status = $2, outcome = $3, reason = $4, pr_url = $5,
                                 retries = retries + $6,
                                 run_after = CASE WHEN $7::float8 IS NULL THEN run_after
                                             ELSE now() + make_interval(secs => $7) END,
                                 locked_by = NULL, locked_until = NULL, updated_at = now()
                 WHERE id = $1
                 RETURNING id, repo_id, issue_ref, ledger_key, source, priority, sla_deadline,
                           status, outcome, attempts, locked_by, locked_until, created_at,
                           updated_at, run_after, retries, cancel_requested, reason, pr_url,
                           retry_of, review_of, review_round, shadow, publish_of",
                run.job_id.0,
                end.job_status().as_str(),
                outcome,
                end.reason(),
                pr_url,
                retried,
                delay,
            )
            .fetch_one(&mut *tx)
            .await?;
            // The last part of a feature merged into its integration
            // branch (#678): the job that planned it opens the one PR.
            if outcome == Some("integrated") {
                crate::dag::deliver_when_integrated(&mut tx, run.job_id).await?;
            }
            row.try_into()
        }
        .await;
        tx::commit(tx, work).await
    }

    /// Jobs whose lease ran out (their worker died or hung): the live run
    /// is marked `interrupted` and the job queued again from the start,
    /// or failed once `max_retries` are spent, or cancelled when that was
    /// asked for. Returns the jobs handled.
    pub async fn reclaim_expired(&self, max_retries: u32) -> Result<Vec<JobId>, StoreError> {
        let max = i32::try_from(max_retries).unwrap_or(i32::MAX);
        let ids = sqlx::query_scalar!(
            "WITH expired AS (
                 SELECT id FROM jobs WHERE status = 'running' AND locked_until < now()
                 ORDER BY id LIMIT $2
                 FOR UPDATE SKIP LOCKED
             ),
             closed AS (
                 UPDATE runs SET status = 'interrupted', error = 'lease expired',
                                 ended_at = now()
                 WHERE job_id IN (SELECT id FROM expired) AND status = 'running'
             )
             UPDATE jobs SET
                 status = CASE WHEN cancel_requested THEN 'cancelled'
                               WHEN retries < $1 THEN 'queued'
                               ELSE 'failed' END,
                 reason = CASE WHEN cancel_requested THEN 'cancelled; its lease expired'
                               WHEN retries < $1 THEN 'lease expired; queued again'
                               ELSE 'lease expired with no retry left' END,
                 retries = retries + 1, run_after = now(),
                 locked_by = NULL, locked_until = NULL, updated_at = now()
             WHERE id IN (SELECT id FROM expired)
             RETURNING id",
            max,
            RECLAIM_BATCH,
        )
        .fetch_all(&mut *self.db().await?)
        .await?;
        Ok(ids.into_iter().map(JobId).collect())
    }

    /// A queued job is cancelled at once; a running one is marked, and its
    /// worker stops it when it next renews the lease. `Conflict` when the
    /// job has ended.
    pub async fn request_cancel(&self, job: JobId) -> Result<Job, StoreError> {
        self.request_cancel_by(job, &Actor::system()).await
    }

    /// [`Store::request_cancel`], audited as done by `actor`.
    pub async fn request_cancel_by(&self, job: JobId, actor: &Actor) -> Result<Job, StoreError> {
        let mut tx = self.begin().await?;
        let work = async {
            let row = sqlx::query_as!(
                JobRow,
                "UPDATE jobs SET cancel_requested = true,
                     status = CASE WHEN status = 'queued' THEN 'cancelled' ELSE status END,
                     reason = CASE WHEN status = 'queued' THEN 'cancelled before it ran'
                                   ELSE reason END,
                     updated_at = now()
                 WHERE id = $1 AND status IN ('queued', 'running')
                 RETURNING id, repo_id, issue_ref, ledger_key, source, priority, sla_deadline,
                           status, outcome, attempts, locked_by, locked_until, created_at,
                           updated_at, run_after, retries, cancel_requested, reason, pr_url,
                           retry_of, review_of, review_round, shadow, publish_of",
                job.0,
            )
            .fetch_optional(&mut *tx)
            .await?;
            let Some(row) = row else {
                return Err(self.ended_or_missing(job).await);
            };
            let cancelled: Job = row.try_into()?;
            audit::record(
                &mut tx,
                actor,
                "job.cancel",
                Target::of_job(&cancelled),
                serde_json::json!({}),
            )
            .await?;
            Ok::<_, StoreError>(cancelled)
        }
        .await;
        tx::commit(tx, work).await
    }

    /// A new job for the issue of a failed or cancelled one, with a ledger
    /// of its own (`<key>-r<n>`) and so a budget of its own. A job that is
    /// done has the agent's result and is not run again; `BudgetSpent`
    /// when the repo's monthly budget is (#31).
    pub async fn retry_job(&self, job: JobId) -> Result<Job, StoreError> {
        self.retry_job_by(job, &Actor::system()).await
    }

    /// [`Store::retry_job`], audited as done by `actor`.
    pub async fn retry_job_by(&self, job: JobId, actor: &Actor) -> Result<Job, StoreError> {
        let mut tx = self.begin().await?;
        let work = async {
            let old = sqlx::query!(
                "SELECT repo_id, issue_ref, ledger_key, source, priority, sla_deadline,
                        status, review_of, review_round, parent_job_id, plan_key, shadow,
                        publish_of
                 FROM jobs WHERE id = $1 FOR UPDATE",
                job.0,
            )
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("job {}", job.0)))?;
            let status = JobStatus::decode("jobs.status", &old.status)?;
            if !matches!(status, JobStatus::Failed | JobStatus::Cancelled) {
                return Err(StoreError::Conflict(format!(
                    "job {} is {}; only a failed or cancelled job is retried",
                    job.0,
                    status.as_str()
                )));
            }
            budget::check(&mut tx, &self.budget, crate::RepoId(old.repo_id)).await?;
            if let Some(parent) = old.parent_job_id {
                crate::epic::check(&mut tx, &self.budget, JobId(parent)).await?;
            }
            let base = retry_base(&old.ledger_key);
            let taken = sqlx::query_scalar!(
                "SELECT ledger_key FROM jobs WHERE starts_with(ledger_key, $1)",
                base,
            )
            .fetch_all(&mut *tx)
            .await?;
            let key = IssueId::parse(next_retry_key(base, &taken))?;
            let row = sqlx::query_as!(
                JobRow,
                "INSERT INTO jobs (repo_id, issue_ref, ledger_key, source, priority, sla_deadline,
                                   retry_of, review_of, review_round, parent_job_id, plan_key,
                                   shadow, publish_of)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                 RETURNING id, repo_id, issue_ref, ledger_key, source, priority, sla_deadline,
                           status, outcome, attempts, locked_by, locked_until, created_at,
                           updated_at, run_after, retries, cancel_requested, reason, pr_url,
                           retry_of, review_of, review_round, shadow, publish_of",
                old.repo_id,
                old.issue_ref,
                key.as_str(),
                old.source,
                old.priority,
                old.sla_deadline,
                job.0,
                // A review round run again is the same round of the same PR.
                old.review_of,
                old.review_round,
                // A sub-job run again stays under its parent (#675), the
                // same sub-job of its plan (#678).
                old.parent_job_id,
                old.plan_key,
                // A shadow job run again stays one; a shadow job's PR asked
                // again still opens it (#699).
                old.shadow,
                old.publish_of,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(StoreError::from_db)?;
            let retried: Job = row.try_into()?;
            // A sub-job run again keeps its place in its feature's DAG
            // (#675): what it depends on, and the jobs that waited for it
            // now wait for the new one.
            sqlx::query!(
                "INSERT INTO job_dependencies (job_id, depends_on)
                 SELECT $1, depends_on FROM job_dependencies WHERE job_id = $2",
                retried.id.0,
                job.0,
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "UPDATE job_dependencies SET depends_on = $1 WHERE depends_on = $2",
                retried.id.0,
                job.0,
            )
            .execute(&mut *tx)
            .await?;
            let detail = serde_json::json!({ "retry_of": job.0 });
            audit::record(
                &mut tx,
                actor,
                "job.retry",
                Target::of_job(&retried),
                detail,
            )
            .await?;
            Ok::<_, StoreError>(retried)
        }
        .await;
        tx::commit(tx, work).await
    }

    /// What the job's ledger has spent over all its runs, in $.
    pub async fn job_spent(&self, ledger_key: &IssueId) -> Result<f64, StoreError> {
        let spent = sqlx::query_scalar!(
            r#"SELECT coalesce(sum(cost_usd), 0) AS "spent!" FROM ledger_events
               WHERE ledger_key = $1"#,
            ledger_key.as_str(),
        )
        .fetch_one(&mut *self.db().await?)
        .await?;
        Ok(spent)
    }

    async fn ended_or_missing(&self, job: JobId) -> StoreError {
        match self.job(job).await {
            Ok(Some(j)) if !live(j.status) => {
                StoreError::Conflict(format!("job {} is already {}", job.0, j.status.as_str()))
            }
            Ok(Some(_)) => StoreError::Conflict(format!("job {} changed; try again", job.0)),
            Ok(None) => StoreError::NotFound(format!("job {}", job.0)),
            Err(e) => e,
        }
    }
}

/// `typst-12-r2` → `typst-12`: retries of retries count from the first.
fn retry_base(key: &str) -> &str {
    match key.rsplit_once("-R") {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => key,
    }
}

/// `<base>-r<n>` with `n` one more than any taken.
fn next_retry_key(base: &str, taken: &[String]) -> String {
    let n = taken
        .iter()
        .filter_map(|k| {
            k.strip_prefix(base)?
                .strip_prefix("-R")?
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(0);
    format!("{base}-r{}", n + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_are_numbered_from_the_first_job() {
        assert_eq!(retry_base("TYPST-12"), "TYPST-12");
        assert_eq!(retry_base("TYPST-12-R3"), "TYPST-12");
        assert_eq!(retry_base("TYPST-R"), "TYPST-R");
        let taken = [
            "TYPST-12".into(),
            "TYPST-12-R1".into(),
            "TYPST-12-R4".into(),
        ];
        assert_eq!(next_retry_key("TYPST-12", &taken), "TYPST-12-r5");
        assert_eq!(next_retry_key("TYPST-12", &[]), "TYPST-12-r1");
        // `TYPST-120` shares the prefix but is another issue.
        assert_eq!(
            next_retry_key("TYPST-12", &["TYPST-120-R9".into()]),
            "TYPST-12-r1"
        );
    }
}

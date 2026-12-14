//! Stacked feature PRs kept on the part below them (#702, ADR 0019 §5): a
//! `restack` job moves the parts of a feature stacked above one that
//! changed, or whose PR was merged. A feature's restacks run one at a time,
//! so two never move the same branches at once.

use std::time::{SystemTime, UNIX_EPOCH};

use aegis_ledger::IssueId;

use crate::deliveries::queue_in;
use crate::jobs::JobRow;
use crate::tx;
use crate::{Actor, Delivered, Job, JobId, JobSource, NewJob, RepoId, Store, StoreError};

/// The most parts a restack follows above the one that changed.
const MAX_STACK: i32 = crate::MAX_SUB_JOBS as i32;

/// The room a restack's ledger key leaves for the part's own key.
const BELOW_KEY_IN_KEY: usize = 96;

/// What a `restack` job moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restack {
    /// The job that planned the feature.
    pub parent: JobId,
    /// The part that changed or was merged; the parts above it move.
    pub below: JobId,
    /// The commit `below`'s branch was at when its PR was merged, in full;
    /// `None` when it changed but is not merged.
    pub merged_head: Option<String>,
}

impl Store {
    /// Queues a restack of the parts stacked above the sub-job `below`,
    /// after its branch changed or, with `merged_head`, its PR was merged
    /// from that commit. `None` when `below` is no sub-job or no part above
    /// it opened its PR yet: nothing to move. `Duplicate` when the same
    /// restack is already queued, or that merge was already moved off; one queued while another of the feature
    /// runs waits for it. `merged_head` is a full commit id.
    pub async fn queue_restack(
        &self,
        below: JobId,
        merged_head: Option<&str>,
        actor: &Actor,
    ) -> Result<Option<Delivered>, StoreError> {
        if let Some(head) = merged_head
            && !is_commit(head)
        {
            return Err(StoreError::Invalid {
                field: "merged_head",
                message: "not a full commit id".into(),
            });
        }
        let mut tx = self.begin().await?;
        let work = async {
            let Some(part) = sqlx::query!(
                "SELECT parent_job_id, repo_id, ledger_key FROM jobs WHERE id = $1",
                below.0,
            )
            .fetch_optional(&mut *tx)
            .await?
            else {
                return Ok(tx::Done::Discard(None));
            };
            let Some(parent) = part.parent_job_id else {
                return Ok(tx::Done::Discard(None));
            };
            sqlx::query!(
                "SELECT pg_advisory_xact_lock(hashtextextended('restacks', $1))",
                parent,
            )
            .execute(&mut *tx)
            .await?;
            let above = sqlx::query_scalar!(
                r#"SELECT EXISTS (
                     SELECT 1 FROM job_dependencies d JOIN jobs j ON j.id = d.job_id
                     WHERE d.depends_on = $1 AND j.status = 'done' AND j.outcome = 'pr_opened'
                   ) AS "above!""#,
                below.0,
            )
            .fetch_one(&mut *tx)
            .await?;
            if !above {
                return Ok(tx::Done::Discard(None));
            }
            // A merge is moved off once, whatever came of it: a delivery
            // sent again moves nothing.
            let queued = sqlx::query_scalar!(
                r#"SELECT EXISTS (
                     SELECT 1 FROM feature_restacks r JOIN jobs j ON j.id = r.job_id
                     WHERE r.parent_job_id = $1 AND r.below_job_id = $2
                       AND r.merged_head IS NOT DISTINCT FROM $3
                       AND (j.status = 'queued' OR r.merged_head IS NOT NULL)
                   ) AS "queued!""#,
                parent,
                below.0,
                merged_head,
            )
            .fetch_one(&mut *tx)
            .await?;
            if queued {
                return Ok(tx::Done::Discard(Some(Delivered::Duplicate)));
            }
            let job = new_restack(RepoId(part.repo_id), below, &part.ledger_key)?;
            let detail = serde_json::json!({
                "restack_of": parent,
                "below": below.0,
                "merged_head": merged_head,
            });
            let (id, delivered) = queue_in(&mut tx, &self.budget, actor, detail, &job).await?;
            if matches!(delivered, Delivered::Queued(_) | Delivered::Refused(_)) {
                sqlx::query!(
                    "INSERT INTO feature_restacks (job_id, parent_job_id, below_job_id, merged_head)
                     VALUES ($1, $2, $3, $4)",
                    id.0,
                    parent,
                    below.0,
                    merged_head,
                )
                .execute(&mut *tx)
                .await?;
            }
            Ok::<_, StoreError>(tx::Done::Commit(Some(delivered)))
        }
        .await;
        tx::end(tx, work).await
    }

    /// What the `restack` job `job` moves; `None` for any other job.
    pub async fn restack_of(&self, job: JobId) -> Result<Option<Restack>, StoreError> {
        Ok(sqlx::query!(
            "SELECT parent_job_id, below_job_id, merged_head FROM feature_restacks
             WHERE job_id = $1",
            job.0,
        )
        .fetch_optional(&mut *self.db().await?)
        .await?
        .map(|r| Restack {
            parent: JobId(r.parent_job_id),
            below: JobId(r.below_job_id),
            merged_head: r.merged_head,
        }))
    }

    /// The parts of the feature `parent` planned whose PR a restack was
    /// queued for as merged: those no part goes on any more.
    pub async fn merged_parts(&self, parent: JobId) -> Result<Vec<JobId>, StoreError> {
        Ok(sqlx::query_scalar!(
            "SELECT DISTINCT below_job_id FROM feature_restacks
             WHERE parent_job_id = $1 AND merged_head IS NOT NULL
             ORDER BY 1",
            parent.0,
        )
        .fetch_all(&mut *self.db().await?)
        .await?
        .into_iter()
        .map(JobId)
        .collect())
    }

    /// The jobs stacked above `below`, nearest first: those that depend on
    /// it, then those that depend on them, and so on; a job retried is
    /// left for its retry, which depends on the same. A stack has one job
    /// at each level; the caller checks that.
    pub async fn stacked_above(&self, below: JobId) -> Result<Vec<(u32, Job)>, StoreError> {
        let rows = sqlx::query!(
            r#"WITH RECURSIVE chain (id, depth) AS (
                   SELECT d.job_id, 1 FROM job_dependencies d
                   WHERE d.depends_on = $1
                     AND NOT EXISTS (SELECT 1 FROM jobs r WHERE r.retry_of = d.job_id)
                   UNION
                   SELECT d.job_id, c.depth + 1 FROM job_dependencies d
                   JOIN chain c ON d.depends_on = c.id
                   WHERE c.depth < $2
                     AND NOT EXISTS (SELECT 1 FROM jobs r WHERE r.retry_of = d.job_id)
               )
               SELECT min(depth) AS "depth!", id AS "id!" FROM chain
               GROUP BY id ORDER BY 1, 2"#,
            below.0,
            MAX_STACK,
        )
        .fetch_all(&mut *self.db().await?)
        .await?;
        let mut stack = Vec::with_capacity(rows.len());
        for row in rows {
            let job = self
                .job(JobId(row.id))
                .await?
                .ok_or_else(|| StoreError::NotFound(format!("job {}", row.id)))?;
            stack.push((u32::try_from(row.depth).unwrap_or(u32::MAX), job));
        }
        Ok(stack)
    }

    /// The sub-job of `repo` whose agent branch is `agent/<key>`, `key`
    /// in any case; `None` when no sub-job has it.
    pub async fn sub_job_by_key(&self, repo: RepoId, key: &str) -> Result<Option<Job>, StoreError> {
        sqlx::query_as!(
            JobRow,
            "SELECT id, repo_id, issue_ref, ledger_key, source, priority, sla_deadline,
                    status, outcome, attempts, locked_by, locked_until, created_at, updated_at,
                    run_after, retries, cancel_requested, reason, pr_url, retry_of, review_of, review_round, shadow, publish_of
             FROM jobs
             WHERE repo_id = $1 AND ledger_key = upper($2) AND parent_job_id IS NOT NULL
             ORDER BY id DESC LIMIT 1",
            repo.0,
            key,
        )
        .fetch_optional(&mut *self.db().await?)
        .await?
        .map(Job::try_from)
        .transpose()
    }
}

/// The job of a restack above `below`, whose ledger key is `below_key`.
fn new_restack(repo: RepoId, below: JobId, below_key: &str) -> Result<NewJob, StoreError> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let short: String = below_key.chars().take(BELOW_KEY_IN_KEY).collect();
    let ledger_key =
        IssueId::parse(format!("{short}-RS-{ms}")).map_err(|e| StoreError::Invalid {
            field: "ledger_key",
            message: e.to_string(),
        })?;
    Ok(NewJob {
        repo_id: repo,
        issue_ref: format!("restack above job {} at {ms}", below.0),
        ledger_key,
        source: JobSource::Restack,
        priority: None,
        sla_deadline: None,
    })
}

/// A full commit id: 40 (SHA-1) or 64 (SHA-256) lowercase hex digits.
fn is_commit(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_full_lowercase_commit_ids_are_merged_heads() {
        assert!(is_commit(&"a".repeat(40)));
        assert!(is_commit(&"0".repeat(64)));
        assert!(!is_commit("abc123"));
        assert!(!is_commit(&"A".repeat(40)));
        assert!(!is_commit(&"g".repeat(40)));
    }

    #[test]
    fn a_restack_s_key_fits_the_ledger_whatever_the_part_s_key() {
        let job = new_restack(RepoId(1), JobId(7), &"K".repeat(128)).expect("a key");
        assert!(job.ledger_key.as_str().len() <= 128);
        assert_eq!(job.source, JobSource::Restack);
    }
}

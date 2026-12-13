//! Claiming the next queued job (#23), by SLA level and then the oldest
//! (#524), sharing workers between tenants (#525), one tenant at a time
//! (#830).
//!
//! A claim reads how many jobs run, then starts one more; two claims must
//! not read the same count. Each claim used to take one lock for the whole
//! instance. Now it takes:
//!
//! - its worker's lock, waiting for it: `worker.max_workers` counts the
//!   jobs one worker runs;
//! - the lock of the tenant it claims from: `repos.max_concurrent_jobs`
//!   and `tenants.max_concurrent_jobs` count jobs of one tenant only (a
//!   repo is in one tenant).
//!
//! Claims for different tenants then run side by side. A claim tries the
//! tenants in the order their best job would be claimed, and skips one
//! whose lock is taken: it never waits for a tenant lock while it holds
//! another, so two claims cannot wait for each other. Only when every
//! tenant with work was taken does it end, then wait for the first of them
//! in a new transaction that holds no tenant lock yet, and looks again if
//! that tenant has nothing left. A repo moved to another tenant takes both
//! tenants' locks. The reasons a claim
//! writes on waiting jobs are those of the tenant it holds: two claims
//! never write the same rows.

use std::time::Duration;

use sqlx::PgConnection;

use crate::jobs::{JobRow, RunRow};
use crate::queue::{Claim, secs};

use crate::{Store, StoreError, TenantId, budget, tx};

/// The advisory lock of a tenant's claims, `hashtextextended` of this and
/// the tenant's id.
pub(crate) const TENANT_LOCK: &str = "aegis-claim-tenant";

/// The advisory lock of the claims of a feature's restacks (#702), keyed
/// by the job that planned it: its parts may sit in repos of different
/// tenants.
const RESTACK_LOCK: &str = "aegis-claim-restack";

/// Rounds of a claim at most: each waits for a tenant being claimed from,
/// then looks at every tenant again.
const ROUNDS: usize = 4;

/// How a claim's transaction ended.
enum Pass {
    Claimed(Box<Claim>),
    /// No job to claim.
    Nothing,
    /// No job claimed in the tenants that were free; this one, the first
    /// with work, was being claimed from.
    Busy(TenantId),
}

impl Store {
    /// The next queued job `worker` may take, by SLA level (`P1` first; each
    /// `sla_aging` waited lifts a job one level) and then the oldest, while it holds fewer than
    /// `max_workers` and the job's repo runs fewer than its
    /// `max_concurrent_jobs` and has budget left this month (#31), now
    /// running under a lease of `lease`; `None` when there is none. Queued
    /// jobs of a repo whose budget is spent, or that is paused (#374), wait,
    /// and say so; while every agent is paused (#510) none is claimed.
    pub async fn claim_job(
        &self,
        worker: &str,
        lease: Duration,
        max_workers: u32,
    ) -> Result<Option<Claim>, StoreError> {
        // The free tenants first. When every tenant with work was being
        // claimed from, wait for the first of them; when it has nothing
        // left, the others may have: look again.
        for _ in 0..ROUNDS {
            let tenant = match self.claim_pass(worker, lease, max_workers, None).await? {
                Pass::Claimed(claim) => return Ok(Some(*claim)),
                Pass::Nothing => return Ok(None),
                Pass::Busy(tenant) => tenant,
            };
            if let Pass::Claimed(claim) = self
                .claim_pass(worker, lease, max_workers, Some(tenant))
                .await?
            {
                return Ok(Some(*claim));
            }
        }
        // Still contended: the next poll tries again.
        Ok(None)
    }

    /// One transaction of a claim: from the tenants whose lock is free,
    /// or, with `wait_for`, from that tenant once its lock is.
    async fn claim_pass(
        &self,
        worker: &str,
        lease: Duration,
        max_workers: u32,
        wait_for: Option<TenantId>,
    ) -> Result<Pass, StoreError> {
        let mut tx = self.pool.begin().await?;
        let work = async {
            sqlx::query(
                "SELECT pg_advisory_xact_lock(hashtextextended('aegis-claim-worker:' || $1, 0))",
            )
            .bind(worker)
            .execute(&mut *tx)
            .await?;
            // Every agent paused (#510): nothing is claimed; the queued
            // jobs keep the reason written, as they wait for it.
            if crate::instance_pause::hold_all(&mut tx).await?.is_some() {
                return Ok(tx::Done::Commit(Pass::Nothing));
            }
            let running = sqlx::query_scalar!(
                r#"SELECT count(*) AS "n!" FROM jobs WHERE status = 'running' AND locked_by = $1"#,
                worker,
            )
            .fetch_one(&mut *tx)
            .await?;
            if running >= i64::from(max_workers) {
                return Ok(tx::Done::Discard(Pass::Nothing));
            }
            let tenants = match wait_for {
                Some(tenant) => {
                    lock(&mut tx, TENANT_LOCK, tenant.0).await?;
                    vec![tenant]
                }
                None => self.tenants_with_work(&mut tx).await?,
            };
            let mut busy = None;
            for tenant in tenants {
                if wait_for.is_none() && !try_lock(&mut tx, TENANT_LOCK, tenant.0).await? {
                    busy.get_or_insert(tenant);
                    continue;
                }
                if let Some(claim) = self.claim_in(&mut tx, tenant, worker, lease).await? {
                    return Ok(tx::Done::Commit(Pass::Claimed(Box::new(claim))));
                }
            }
            // Nothing to claim: the reasons `hold_spent` wrote go with it, as
            // before #328.
            Ok::<_, StoreError>(tx::Done::Discard(busy.map_or(Pass::Nothing, Pass::Busy)))
        }
        .await;
        tx::end(tx, work).await
    }

    /// The tenants with a job that may be due, in the order their best one
    /// would be claimed: as [`Self::claim_in`] orders jobs, by SLA level,
    /// then the tenant running the fewest jobs (#525), then the sooner
    /// deadline and the oldest. The limits are checked once a tenant is
    /// locked.
    async fn tenants_with_work(
        &self,
        conn: &mut PgConnection,
    ) -> Result<Vec<TenantId>, StoreError> {
        let rows = sqlx::query_scalar!(
            r#"WITH tbusy AS (
                   SELECT r.tenant_id, count(*) AS n FROM jobs rj
                   JOIN repos r ON r.id = rj.repo_id
                   WHERE rj.status = 'running'
                   GROUP BY r.tenant_id
               )
               SELECT r.tenant_id AS "tenant!" FROM jobs j
               JOIN repos r ON r.id = j.repo_id
               LEFT JOIN tbusy tb ON tb.tenant_id = r.tenant_id
               WHERE j.status = 'queued' AND j.run_after <= now()
                 AND NOT j.cancel_requested
               GROUP BY r.tenant_id, tb.n
               -- The SLA level as `claim_in` reckons it.
               ORDER BY min(GREATEST(1,
                          (CASE j.priority WHEN 'P1' THEN 1 WHEN 'P2' THEN 2
                                           WHEN 'P3' THEN 3 ELSE 4 END)
                          - floor(extract(epoch FROM now() - j.created_at)::float8 / $1::float8)::int)),
                        coalesce(tb.n, 0),
                        min(j.sla_deadline) NULLS LAST,
                        min(j.id)"#,
            self.sla_aging.as_secs_f64().max(1.0),
        )
        .fetch_all(&mut *conn)
        .await?;
        Ok(rows.into_iter().map(TenantId).collect())
    }

    /// The next job of `tenant` within its limits, now running for
    /// `worker`; `None` when there is none. Under the tenant's lock.
    async fn claim_in(
        &self,
        conn: &mut PgConnection,
        tenant: TenantId,
        worker: &str,
        lease: Duration,
    ) -> Result<Option<Claim>, StoreError> {
        let mut held = budget::hold_spent(conn, &self.budget, tenant).await?;
        // Then the repos of contracts whose month is spent (#525).
        held.extend(crate::tenants::hold_spent(conn, &self.budget, tenant).await?);
        // A paused repo's reason is written last: it is the one to act on.
        held.extend(crate::pause::hold_paused(conn, tenant).await?);
        let restacking = restacking_elsewhere(conn, tenant).await?;
        // Sub-jobs of features whose own budget is spent (#675).
        let epics = crate::epic::hold_spent(conn, &self.budget, tenant).await?;
        let row = sqlx::query_as!(
            JobRow,
            "WITH busy AS (
                 SELECT bj.repo_id, count(*) AS n FROM jobs bj
                 JOIN repos br ON br.id = bj.repo_id
                 WHERE bj.status = 'running' AND br.tenant_id = $7
                 GROUP BY bj.repo_id
             ),
             tbusy AS (
                 SELECT r.tenant_id, count(*) AS n FROM jobs rj
                 JOIN repos r ON r.id = rj.repo_id
                 WHERE rj.status = 'running' AND r.tenant_id = $7
                 GROUP BY r.tenant_id
             ),
             next AS (
                 SELECT j.id FROM jobs j
                 JOIN repos r ON r.id = j.repo_id
                 JOIN tenants t ON t.id = r.tenant_id
                 LEFT JOIN busy b ON b.repo_id = j.repo_id
                 LEFT JOIN tbusy tb ON tb.tenant_id = r.tenant_id
                 WHERE j.status = 'queued' AND j.run_after <= now()
                   AND r.tenant_id = $7
                   AND NOT j.cancel_requested
                   AND coalesce(b.n, 0) < r.max_concurrent_jobs
                   -- A contract's cap over all its repos (#525).
                   AND (t.max_concurrent_jobs IS NULL
                        OR coalesce(tb.n, 0) < t.max_concurrent_jobs)
                   AND j.repo_id <> ALL($3)
                   -- A sub-job waits for the jobs it depends on to open
                   -- their PR (#675), or to be merged into their
                   -- feature's integration branch (#678); it holds back
                   -- no other job.
                   AND NOT EXISTS (
                       SELECT 1 FROM job_dependencies d
                       JOIN jobs p ON p.id = d.depends_on
                       WHERE d.job_id = j.id
                         AND (p.status <> 'done'
                              OR p.outcome IS NULL
                              OR p.outcome NOT IN ('pr_opened', 'integrated')))
                   AND (j.parent_job_id IS NULL OR j.parent_job_id <> ALL($6))
                   -- A feature's restacks run one at a time (#702).
                   AND NOT EXISTS (
                       SELECT 1 FROM feature_restacks fr
                       JOIN feature_restacks o ON o.parent_job_id = fr.parent_job_id
                                              AND o.job_id <> fr.job_id
                       JOIN jobs oj ON oj.id = o.job_id
                       WHERE fr.job_id = j.id AND oj.status = 'running')
                   -- Nor while another claim may start one of them.
                   AND NOT EXISTS (
                       SELECT 1 FROM feature_restacks fl
                       WHERE fl.job_id = j.id AND fl.parent_job_id = ANY($8))
                 -- By SLA (#524): P1, P2, P3, then jobs with no level;
                 -- each $5 seconds a job has waited lifts it one level,
                 -- so none waits for ever. Then the sooner deadline,
                 -- then the order they came in: FIFO without SLAs.
                 -- `tenants_with_work` orders tenants the same way.
                 ORDER BY GREATEST(1,
                            (CASE j.priority WHEN 'P1' THEN 1 WHEN 'P2' THEN 2
                                             WHEN 'P3' THEN 3 ELSE 4 END)
                            - floor(extract(epoch FROM now() - j.created_at)::float8 / $5::float8)::int),
                          j.sla_deadline NULLS LAST,
                          j.id
                 LIMIT 1
                 FOR UPDATE OF j SKIP LOCKED
             )
             UPDATE jobs SET status = 'running', attempts = attempts + 1, locked_by = $1,
                             locked_until = now() + make_interval(secs => $2),
                             reason = CASE WHEN starts_with(reason, $4) THEN NULL
                                      ELSE reason END,
                             updated_at = now()
             FROM next WHERE jobs.id = next.id
             RETURNING jobs.id, repo_id, issue_ref, ledger_key, source, priority, sla_deadline,
                       status, outcome, attempts, locked_by, locked_until, created_at,
                       updated_at, run_after, retries, cancel_requested, reason, pr_url,
                       retry_of, review_of, review_round, shadow, publish_of",
            worker,
            secs(lease),
            &held,
            budget::waiting_prefix(),
            self.sla_aging.as_secs_f64().max(1.0),
            &epics,
            tenant.0,
            &restacking,
        )
        .fetch_optional(&mut *conn)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let run = sqlx::query_as!(
            RunRow,
            "INSERT INTO runs (job_id, attempt) VALUES ($1, $2)
             RETURNING id, job_id, attempt, status, error, started_at, ended_at",
            row.id,
            row.attempts,
        )
        .fetch_one(&mut *conn)
        .await?;
        Ok(Some(Claim {
            job: row.try_into()?,
            run: run.try_into()?,
        }))
    }
}

/// The features with a restack queued in `tenant` whose lock another
/// claim holds: it may be starting one of their restacks, in this tenant or
/// another. The others' locks are taken, never waited for, so this claim
/// sees a restack another one started.
async fn restacking_elsewhere(
    conn: &mut PgConnection,
    tenant: TenantId,
) -> Result<Vec<i64>, StoreError> {
    let features = sqlx::query_scalar!(
        "SELECT DISTINCT fr.parent_job_id FROM feature_restacks fr
         JOIN jobs j ON j.id = fr.job_id
         JOIN repos r ON r.id = j.repo_id
         WHERE j.status = 'queued' AND r.tenant_id = $1
         ORDER BY fr.parent_job_id",
        tenant.0,
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut busy = Vec::new();
    for feature in features {
        if !try_lock(conn, RESTACK_LOCK, feature).await? {
            busy.push(feature);
        }
    }
    Ok(busy)
}

/// Takes the advisory lock of `key` in `space`, waiting for it.
pub(crate) async fn lock(conn: &mut PgConnection, space: &str, key: i64) -> Result<(), StoreError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, $2))")
        .bind(space)
        .bind(key)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Takes the advisory lock of `key` in `space` if it is free; never waits.
async fn try_lock(conn: &mut PgConnection, space: &str, key: i64) -> Result<bool, StoreError> {
    Ok(
        sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_xact_lock(hashtextextended($1, $2))")
            .bind(space)
            .bind(key)
            .fetch_one(&mut *conn)
            .await?,
    )
}

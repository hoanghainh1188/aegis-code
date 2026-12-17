//! The records the dashboard's KPIs come from (#170): each ledger's saved
//! summary record with its job and repo, in one query, instead of folding
//! every event of every ledger on each page load.

use std::collections::BTreeMap;

use aegis_ledger::{IssueId, IssueRecord, LedgerEvent};
use time::OffsetDateTime;

use crate::{RepoId, Store, StoreError};

/// The job a ledger belongs to, with what the dashboard groups by.
#[derive(Debug, Clone, PartialEq)]
pub struct KpiJob {
    pub repo_id: RepoId,
    pub repo_slug: String,
    /// Its repo's tenant, by slug (#525).
    pub tenant: String,
    /// As the repo was registered; the dashboard lowercases it.
    pub language: String,
    /// Ticket origin (`cli`, `github`, `jira`, `jsm`, ...; lowercased).
    pub source: String,
    pub created_at: OffsetDateTime,
    /// A review round (#245): the ledger of the job that opened the PR,
    /// and which round of it this is.
    pub review_of: Option<IssueId>,
    pub review_round: u32,
    /// The ticket it works on, as its tracker names it.
    pub issue_ref: String,
    /// A shadow job (#699): counted apart from the jobs that write.
    pub shadow: bool,
    /// When its last run ended; `None` while it has not.
    pub ended_at: Option<OffsetDateTime>,
}

/// One ledger's record and its job; `None` for CLI and eval runs.
#[derive(Debug, Clone, PartialEq)]
pub struct KpiRecord {
    pub record: IssueRecord,
    pub job: Option<KpiJob>,
}

/// Events read at once when folding the ledgers whose record is stale.
const READ_PAGE: i64 = 1_000;

/// One row of either query.
struct Row {
    ledger_key: String,
    record: Option<serde_json::Value>,
    stale: bool,
    repo_id: Option<i64>,
    slug: Option<String>,
    language: Option<String>,
    tenant: Option<String>,
    source: Option<String>,
    created_at: Option<OffsetDateTime>,
    review_of: Option<String>,
    review_round: Option<i32>,
    issue_ref: Option<String>,
    shadow: Option<bool>,
    ended_at: Option<OffsetDateTime>,
}

impl Store {
    /// The record of every ledger with events, as folding its events gives
    /// it. With a scope, only the jobs of the repos `within` (when given)
    /// created from `since` (when given): runs outside jobs are then left
    /// out too, and the query reads that scope's jobs alone (#877).
    ///
    /// The saved record is the folded one except when its save failed after
    /// `finished` or `reviewed` was appended: those ledgers, the ones with
    /// such an event newer than their record, are folded here, their events
    /// read in one query. A ledger without a record and without `finished`
    /// has not ended: its record is empty, which no KPI counts, but its
    /// job's groups still show.
    pub async fn kpi_records(
        &self,
        within: Option<&[RepoId]>,
        since: Option<OffsetDateTime>,
    ) -> Result<Vec<KpiRecord>, StoreError> {
        let rows = match (within, since) {
            (None, None) => self.kpi_rows_all().await?,
            _ => {
                let within: Option<Vec<i64>> =
                    within.map(|repos| repos.iter().map(|r| r.0).collect());
                self.kpi_rows_scoped(within.as_deref(), since).await?
            }
        };
        let stale: Vec<String> = rows
            .iter()
            .filter(|r| r.stale)
            .map(|r| r.ledger_key.clone())
            .collect();
        let mut events = self.events_of(&stale).await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let issue = IssueId::parse(row.ledger_key)?;
            let record = match (row.stale, row.record) {
                (true, _) => {
                    let events = events.remove(issue.as_str()).unwrap_or_default();
                    IssueRecord::from_events(issue, &events)
                }
                (false, Some(json)) => {
                    serde_json::from_value(json).map_err(|e| StoreError::Decode {
                        column: "issue_records.record",
                        value: e.to_string(),
                    })?
                }
                (false, None) => IssueRecord::new(issue),
            };
            let job = match (
                row.repo_id,
                row.slug,
                row.language,
                row.source,
                row.created_at,
            ) {
                (
                    Some(repo_id),
                    Some(repo_slug),
                    Some(language),
                    Some(source),
                    Some(created_at),
                ) => Some(KpiJob {
                    repo_id: RepoId(repo_id),
                    repo_slug,
                    tenant: row.tenant.unwrap_or_else(|| "default".into()),
                    language,
                    source,
                    created_at,
                    review_of: row.review_of.map(IssueId::parse).transpose()?,
                    review_round: row
                        .review_round
                        .and_then(|r| u32::try_from(r).ok())
                        .unwrap_or(0),
                    issue_ref: row.issue_ref.unwrap_or_default(),
                    shadow: row.shadow.unwrap_or(false),
                    ended_at: row.ended_at,
                }),
                _ => None,
            };
            out.push(KpiRecord { record, job });
        }
        Ok(out)
    }

    /// Every ledger with events: of a job, with a record, or ended.
    async fn kpi_rows_all(&self) -> Result<Vec<Row>, StoreError> {
        let rows = sqlx::query_as!(
            Row,
            r#"WITH stale AS (
                 SELECT DISTINCT e.ledger_key FROM ledger_events e
                 LEFT JOIN issue_records r ON r.ledger_key = e.ledger_key
                 WHERE e.kind IN ('finished', 'reviewed')
                   AND (r.ledger_key IS NULL OR e.recorded_at > r.updated_at)
               ), keys AS (
                 SELECT ledger_key FROM issue_records
                 UNION SELECT ledger_key FROM stale
                 UNION SELECT ledger_key FROM jobs
               )
               SELECT k.ledger_key AS "ledger_key!",
                      CASE WHEN s.ledger_key IS NULL THEN r.record END AS "record?",
                      s.ledger_key IS NOT NULL AS "stale!",
                      j.repo_id AS "repo_id?", p.slug AS "slug?", p.language AS "language?",
                      t.slug AS "tenant?",
                      j.source AS "source?",
                      j.created_at AS "created_at?",
                      root.ledger_key AS "review_of?", j.review_round AS "review_round?",
                      j.issue_ref AS "issue_ref?", j.shadow AS "shadow?",
                      (SELECT max(u.ended_at) FROM runs u WHERE u.job_id = j.id) AS "ended_at?"
               FROM keys k
               LEFT JOIN stale s ON s.ledger_key = k.ledger_key
               LEFT JOIN issue_records r ON r.ledger_key = k.ledger_key
               LEFT JOIN jobs j ON j.ledger_key = k.ledger_key
               LEFT JOIN repos p ON p.id = j.repo_id
               LEFT JOIN tenants t ON t.id = p.tenant_id
               LEFT JOIN jobs root ON root.id = j.review_of
               WHERE EXISTS (SELECT 1 FROM ledger_events e WHERE e.ledger_key = k.ledger_key)
               ORDER BY k.ledger_key"#,
        )
        .fetch_all(&mut *self.db().await?)
        .await?;
        Ok(rows)
    }

    /// The ledgers of the jobs of the repos `within` created from `since`:
    /// the scope's jobs first, and each one's record asked whether it is
    /// older than its end (`ledger_events_ends`).
    async fn kpi_rows_scoped(
        &self,
        within: Option<&[i64]>,
        since: Option<OffsetDateTime>,
    ) -> Result<Vec<Row>, StoreError> {
        let rows = sqlx::query_as!(
            Row,
            r#"SELECT j.ledger_key AS "ledger_key!",
                      r.record AS "record?",
                      EXISTS (SELECT 1 FROM ledger_events e
                              WHERE e.ledger_key = j.ledger_key
                                AND e.kind IN ('finished', 'reviewed')
                                AND (r.ledger_key IS NULL OR e.recorded_at > r.updated_at))
                        AS "stale!",
                      j.repo_id AS "repo_id?", p.slug AS "slug?", p.language AS "language?",
                      t.slug AS "tenant?",
                      j.source AS "source?",
                      j.created_at AS "created_at?",
                      root.ledger_key AS "review_of?", j.review_round AS "review_round?",
                      j.issue_ref AS "issue_ref?", j.shadow AS "shadow?",
                      (SELECT max(u.ended_at) FROM runs u WHERE u.job_id = j.id) AS "ended_at?"
               FROM jobs j
               JOIN repos p ON p.id = j.repo_id
               LEFT JOIN tenants t ON t.id = p.tenant_id
               LEFT JOIN issue_records r ON r.ledger_key = j.ledger_key
               LEFT JOIN jobs root ON root.id = j.review_of
               WHERE ($1::bigint[] IS NULL OR j.repo_id = ANY($1))
                 AND ($2::timestamptz IS NULL OR j.created_at >= $2)
                 AND EXISTS (SELECT 1 FROM ledger_events e WHERE e.ledger_key = j.ledger_key)
               ORDER BY j.ledger_key"#,
            within,
            since,
        )
        .fetch_all(&mut *self.db().await?)
        .await?;
        Ok(rows)
    }

    /// The events of `keys`, each ledger's in order, in pages of
    /// [`READ_PAGE`]: one query for them all, not one per ledger (#877).
    async fn events_of(
        &self,
        keys: &[String],
    ) -> Result<BTreeMap<String, Vec<LedgerEvent>>, StoreError> {
        let mut out: BTreeMap<String, Vec<LedgerEvent>> = BTreeMap::new();
        if keys.is_empty() {
            return Ok(out);
        }
        let (mut after_key, mut after_id) = (String::new(), 0_i64);
        loop {
            let rows = sqlx::query!(
                r#"SELECT ledger_key AS "ledger_key!", id, event FROM ledger_events
                   WHERE ledger_key = ANY($1) AND (ledger_key, id) > ($2, $3)
                   ORDER BY ledger_key, id LIMIT $4"#,
                keys,
                after_key.as_str(),
                after_id,
                READ_PAGE,
            )
            .fetch_all(&mut *self.db().await?)
            .await?;
            let full = rows.len() as i64 == READ_PAGE;
            for row in rows {
                let event = serde_json::from_value(row.event).map_err(|e| StoreError::Decode {
                    column: "ledger_events.event",
                    value: format!("{} row {}: {e}", row.ledger_key, row.id),
                })?;
                after_id = row.id;
                out.entry(row.ledger_key.clone()).or_default().push(event);
                after_key = row.ledger_key;
            }
            if !full {
                return Ok(out);
            }
        }
    }
}

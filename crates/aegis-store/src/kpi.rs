//! The records the dashboard's KPIs come from (#170): each ledger's saved
//! summary record with its job and repo, in one query, instead of folding
//! every event of every ledger on each page load.

use aegis_ledger::{IssueId, IssueRecord, LedgerStore};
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

impl Store {
    /// The record of every ledger with events, as folding its events gives
    /// it, of the jobs of the repos `within` only when given (runs outside
    /// jobs are then left out too).
    ///
    /// The saved record is the folded one except when its save failed after
    /// `finished` or `reviewed` was appended: those ledgers, the ones with
    /// such an event newer than their record, are folded here. A ledger
    /// without a record and without `finished` has not ended: its record is
    /// empty, which no KPI counts, but its job's groups still show.
    pub async fn kpi_records(
        &self,
        within: Option<&[RepoId]>,
    ) -> Result<Vec<KpiRecord>, StoreError> {
        let within: Option<Vec<i64>> = within.map(|repos| repos.iter().map(|r| r.0).collect());
        let rows = sqlx::query!(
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
               WHERE ($1::bigint[] IS NULL OR j.repo_id = ANY($1))
                 AND EXISTS (SELECT 1 FROM ledger_events e WHERE e.ledger_key = k.ledger_key)
               ORDER BY k.ledger_key"#,
            within.as_deref(),
        )
        .fetch_all(&mut *self.db().await?)
        .await?;
        let ledger = self.ledger();
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let issue = IssueId::parse(row.ledger_key)?;
            let record = match (row.stale, row.record) {
                (true, _) => {
                    let events = ledger.events(&issue).await?;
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
}

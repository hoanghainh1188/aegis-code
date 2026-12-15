//! Cross-repo upgrade campaigns (#757, ADR 0020 Decision 3): a library's
//! release rolled out, in order, to the repos that use it. The library's PR
//! comes first; once a person says it is merged and published, one
//! `upgrade` job per consumer repo is queued, each with its own worktree,
//! gate and PR, and one failing stops none of the others.
//!
//! The budget ceiling holds by construction: every job ends under its own
//! cap (the worker's `max_cost_usd`, [`BudgetRules::job_reserve_usd`]), so
//! a campaign is made only when its ceiling covers a job for the library and
//! each consumer, and its consumers are queued only when what is left of it
//! after the library covers a job for each of them.

use time::OffsetDateTime;

use crate::audit::{self, Target};
use crate::budget::BudgetRules;
use crate::deliveries::queue_in;
use crate::tx;
use crate::{Actor, Delivered, JobId, NewJob, RepoId, Store, StoreError};

/// The most consumer repos one campaign rolls out to.
pub const MAX_CAMPAIGN_CONSUMERS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CampaignId(pub i64);

/// Where a campaign is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CampaignState {
    /// Waiting for the library's PR to be merged and published.
    Library,
    /// The library's PR was merged (its forge said so); waiting for a
    /// person to say it is published.
    LibraryMerged,
    /// The consumers' jobs are queued.
    FannedOut,
}

impl CampaignState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::LibraryMerged => "library_merged",
            Self::FannedOut => "fanned_out",
        }
    }

    fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "library" => Ok(Self::Library),
            "library_merged" => Ok(Self::LibraryMerged),
            "fanned_out" => Ok(Self::FannedOut),
            other => Err(StoreError::Invalid {
                field: "state",
                message: format!("unknown campaign state `{other}`"),
            }),
        }
    }
}

/// What a campaign upgrades, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct NewCampaign {
    pub name: String,
    pub library_repo: RepoId,
    /// The recipe of the library repo's own job; `None` when people make
    /// the library's PR.
    pub library_recipe: Option<String>,
    pub library: String,
    pub from_version: String,
    pub to_version: String,
    /// The recipe each consumer's job runs.
    pub recipe: String,
    /// The repos that use the library, in the order their jobs are queued.
    pub consumers: Vec<RepoId>,
    pub budget_usd: f64,
}

/// One consumer repo of a campaign, and its job once queued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignConsumer {
    pub repo: RepoId,
    pub job: Option<JobId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Campaign {
    pub id: CampaignId,
    pub name: String,
    pub library_repo: RepoId,
    pub library_recipe: Option<String>,
    pub library_job: Option<JobId>,
    pub library: String,
    pub from_version: String,
    pub to_version: String,
    pub recipe: String,
    pub budget_usd: f64,
    pub state: CampaignState,
    pub created_by: String,
    pub created_at: OffsetDateTime,
    pub library_merged_at: Option<OffsetDateTime>,
    pub published_by: Option<String>,
    pub published_at: Option<OffsetDateTime>,
    pub consumers: Vec<CampaignConsumer>,
}

impl Campaign {
    /// Every repo of the campaign, the library's first.
    pub fn repos(&self) -> Vec<RepoId> {
        std::iter::once(self.library_repo)
            .chain(self.consumers.iter().map(|c| c.repo))
            .collect()
    }

    /// Every job of the campaign so far, the library's first.
    pub fn jobs(&self) -> Vec<JobId> {
        self.library_job
            .into_iter()
            .chain(self.consumers.iter().filter_map(|c| c.job))
            .collect()
    }
}

struct CampaignRow {
    id: i64,
    name: String,
    library_repo_id: i64,
    library_recipe: Option<String>,
    library_job_id: Option<i64>,
    library: String,
    from_version: String,
    to_version: String,
    recipe: String,
    budget_usd: f64,
    state: String,
    created_by: String,
    created_at: OffsetDateTime,
    library_merged_at: Option<OffsetDateTime>,
    published_by: Option<String>,
    published_at: Option<OffsetDateTime>,
}

impl CampaignRow {
    fn into_campaign(self, consumers: Vec<CampaignConsumer>) -> Result<Campaign, StoreError> {
        Ok(Campaign {
            id: CampaignId(self.id),
            name: self.name,
            library_repo: RepoId(self.library_repo_id),
            library_recipe: self.library_recipe,
            library_job: self.library_job_id.map(JobId),
            library: self.library,
            from_version: self.from_version,
            to_version: self.to_version,
            recipe: self.recipe,
            budget_usd: self.budget_usd,
            state: CampaignState::parse(&self.state)?,
            created_by: self.created_by,
            created_at: self.created_at,
            library_merged_at: self.library_merged_at,
            published_by: self.published_by,
            published_at: self.published_at,
            consumers,
        })
    }
}

/// The ceiling `budget_usd` covers `jobs` jobs at their cap.
fn covers(rules: &BudgetRules, budget_usd: f64, jobs: usize) -> bool {
    budget_usd >= rules.job_reserve_usd * jobs as f64
}

fn check(new: &NewCampaign, rules: &BudgetRules) -> Result<(), StoreError> {
    let invalid = |field, message: String| Err(StoreError::Invalid { field, message });
    if new.consumers.is_empty() || new.consumers.len() > MAX_CAMPAIGN_CONSUMERS {
        return invalid("consumers", format!("1 to {MAX_CAMPAIGN_CONSUMERS} repos"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for repo in &new.consumers {
        if *repo == new.library_repo {
            return invalid(
                "consumers",
                "the library's repo is not its own consumer".into(),
            );
        }
        if !seen.insert(repo.0) {
            return invalid("consumers", format!("repo {} is named twice", repo.0));
        }
    }
    if !(new.budget_usd.is_finite() && new.budget_usd > 0.0) {
        return invalid("budget_usd", "above 0".into());
    }
    let jobs = new.consumers.len() + usize::from(new.library_recipe.is_some());
    if !covers(rules, new.budget_usd, jobs) {
        return invalid(
            "budget_usd",
            format!(
                "${:.2} does not cover {jobs} jobs at their cap of ${:.2} each (${:.2})",
                new.budget_usd,
                rules.job_reserve_usd,
                rules.job_reserve_usd * jobs as f64
            ),
        );
    }
    Ok(())
}

impl Store {
    /// Makes a campaign, and with `library_job` queues the library repo's
    /// job in the same transaction. Refused when the ceiling does not cover
    /// every job at its cap, or the library's job cannot be queued (its
    /// repo's month is spent, or the same upgrade is already live there).
    pub async fn create_campaign_by(
        &self,
        new: &NewCampaign,
        library_job: Option<&NewJob>,
        actor: &Actor,
    ) -> Result<Campaign, StoreError> {
        check(new, &self.budget)?;
        if library_job.is_some() != new.library_recipe.is_some() {
            return Err(StoreError::Invalid {
                field: "library_recipe",
                message: "a library job comes with its recipe, and only then".into(),
            });
        }
        let mut tx = self.begin().await?;
        let work = async {
            let library_job_id = match library_job {
                None => None,
                Some(job) => {
                    let detail = serde_json::json!({ "campaign": new.name });
                    match queue_in(&mut tx, &self.budget, actor, detail, job).await? {
                        (id, Delivered::Queued(_)) => Some(id),
                        (_, Delivered::Refused(job)) => {
                            return Err(StoreError::BudgetSpent(job.reason.unwrap_or_default()));
                        }
                        (id, Delivered::AlreadyLive(_)) => {
                            return Err(StoreError::Conflict(format!(
                                "the library's repo already has this upgrade in job {}",
                                id.0
                            )));
                        }
                        (_, Delivered::Duplicate) => {
                            return Err(StoreError::Conflict("already queued".into()));
                        }
                    }
                }
            };
            let id = sqlx::query_scalar!(
                "INSERT INTO upgrade_campaigns (name, library_repo_id, library_recipe,
                     library_job_id, library, from_version, to_version, recipe, budget_usd,
                     created_by)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 RETURNING id",
                new.name,
                new.library_repo.0,
                new.library_recipe,
                library_job_id.map(|j| j.0),
                new.library,
                new.from_version,
                new.to_version,
                new.recipe,
                new.budget_usd,
                actor.name,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| match StoreError::from_db(e) {
                StoreError::NotFound(_) => {
                    StoreError::NotFound(format!("repo {}", new.library_repo.0))
                }
                other => other,
            })?;
            for (position, repo) in new.consumers.iter().enumerate() {
                sqlx::query!(
                    "INSERT INTO upgrade_campaign_consumers (campaign_id, repo_id, position)
                     VALUES ($1, $2, $3)",
                    id,
                    repo.0,
                    i32::try_from(position).unwrap_or(i32::MAX),
                )
                .execute(&mut *tx)
                .await
                .map_err(|e| match StoreError::from_db(e) {
                    StoreError::NotFound(_) => StoreError::NotFound(format!("repo {}", repo.0)),
                    other => other,
                })?;
            }
            audit::record(
                &mut tx,
                actor,
                "campaign.create",
                Target {
                    repo: Some(new.library_repo),
                    job: library_job_id,
                },
                serde_json::json!({
                    "campaign": id,
                    "name": new.name,
                    "library": new.library,
                    "from": new.from_version,
                    "to": new.to_version,
                    "consumers": new.consumers.iter().map(|r| r.0).collect::<Vec<_>>(),
                    "budget_usd": new.budget_usd,
                }),
            )
            .await?;
            Ok::<_, StoreError>(tx::Done::Commit(CampaignId(id)))
        }
        .await;
        let id = tx::end(tx, work).await?;
        self.campaign(id)
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("campaign {}", id.0)))
    }

    pub async fn campaign(&self, id: CampaignId) -> Result<Option<Campaign>, StoreError> {
        let Some(row) = sqlx::query_as!(
            CampaignRow,
            "SELECT id, name, library_repo_id, library_recipe, library_job_id, library,
                    from_version, to_version, recipe, budget_usd, state, created_by, created_at,
                    library_merged_at, published_by, published_at
             FROM upgrade_campaigns WHERE id = $1",
            id.0,
        )
        .fetch_optional(&mut *self.db().await?)
        .await?
        else {
            return Ok(None);
        };
        let consumers = self.campaign_consumers(id).await?;
        row.into_campaign(consumers).map(Some)
    }

    async fn campaign_consumers(
        &self,
        id: CampaignId,
    ) -> Result<Vec<CampaignConsumer>, StoreError> {
        Ok(sqlx::query!(
            "SELECT repo_id, job_id FROM upgrade_campaign_consumers
             WHERE campaign_id = $1 ORDER BY position",
            id.0,
        )
        .fetch_all(&mut *self.db().await?)
        .await?
        .into_iter()
        .map(|r| CampaignConsumer {
            repo: RepoId(r.repo_id),
            job: r.job_id.map(JobId),
        })
        .collect())
    }

    /// The newest campaigns first, at most `limit`.
    pub async fn campaigns(&self, limit: i64) -> Result<Vec<Campaign>, StoreError> {
        let rows = sqlx::query_as!(
            CampaignRow,
            "SELECT id, name, library_repo_id, library_recipe, library_job_id, library,
                    from_version, to_version, recipe, budget_usd, state, created_by, created_at,
                    library_merged_at, published_by, published_at
             FROM upgrade_campaigns ORDER BY id DESC LIMIT $1",
            limit.clamp(1, 500),
        )
        .fetch_all(&mut *self.db().await?)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let consumers = self.campaign_consumers(CampaignId(row.id)).await?;
            out.push(row.into_campaign(consumers)?);
        }
        Ok(out)
    }

    /// What the jobs of a campaign spent, over all their runs, in $.
    pub async fn campaign_spent(&self, id: CampaignId) -> Result<f64, StoreError> {
        Ok(sqlx::query_scalar!(
            r#"SELECT coalesce(sum(e.cost_usd), 0) AS "spent!"
               FROM ledger_events e JOIN jobs j ON j.ledger_key = e.ledger_key
               WHERE j.id IN (SELECT library_job_id FROM upgrade_campaigns WHERE id = $1
                              UNION
                              SELECT job_id FROM upgrade_campaign_consumers
                              WHERE campaign_id = $1)"#,
            id.0,
        )
        .fetch_one(&mut *self.db().await?)
        .await?)
    }

    /// The campaigns whose library job opened the PR `pr_url`, now merged:
    /// they wait for a person to say the library is published.
    pub async fn campaign_library_merged(
        &self,
        pr_url: &str,
    ) -> Result<Vec<CampaignId>, StoreError> {
        Ok(sqlx::query_scalar!(
            "UPDATE upgrade_campaigns c SET state = 'library_merged', library_merged_at = now()
             FROM jobs j
             WHERE j.id = c.library_job_id AND j.pr_url = $1 AND c.state = 'library'
             RETURNING c.id",
            pr_url,
        )
        .fetch_all(&mut *self.db().await?)
        .await?
        .into_iter()
        .map(CampaignId)
        .collect())
    }

    /// A person said the library is merged and published: queues `jobs`,
    /// one per consumer repo, each recorded on its consumer. Refused when
    /// the campaign has fanned out already, when its library job has not
    /// opened its PR, or when what is left of its ceiling does not cover a
    /// job for each consumer. A consumer whose repo's month is spent gets
    /// its job recorded cancelled with the reason; one that already has the
    /// same upgrade live keeps that job. Neither stops the others.
    pub async fn fan_out_campaign_by(
        &self,
        id: CampaignId,
        jobs: &[NewJob],
        actor: &Actor,
    ) -> Result<Campaign, StoreError> {
        let mut tx = self.begin().await?;
        let work = async {
            let Some(c) = sqlx::query!(
                r#"SELECT c.state, c.budget_usd, c.library_repo_id, c.library_job_id,
                          j.status AS "job_status?", j.outcome AS "job_outcome?"
                   FROM upgrade_campaigns c LEFT JOIN jobs j ON j.id = c.library_job_id
                   WHERE c.id = $1 FOR UPDATE OF c"#,
                id.0,
            )
            .fetch_optional(&mut *tx)
            .await?
            else {
                return Err(StoreError::NotFound(format!("campaign {}", id.0)));
            };
            if c.state == CampaignState::FannedOut.as_str() {
                return Err(StoreError::Conflict(format!(
                    "campaign {} has queued its consumers' jobs already",
                    id.0
                )));
            }
            if c.library_job_id.is_some()
                && !(c.job_status.as_deref() == Some("done")
                    && c.job_outcome.as_deref() == Some("pr_opened"))
            {
                return Err(StoreError::Conflict(format!(
                    "the library's job {} has not opened its PR: the consumers wait for it",
                    c.library_job_id.unwrap_or_default()
                )));
            }
            let consumers: Vec<i64> = sqlx::query_scalar!(
                "SELECT repo_id FROM upgrade_campaign_consumers
                 WHERE campaign_id = $1 ORDER BY position",
                id.0,
            )
            .fetch_all(&mut *tx)
            .await?;
            let named: Vec<i64> = jobs.iter().map(|j| j.repo_id.0).collect();
            if named != consumers {
                return Err(StoreError::Invalid {
                    field: "jobs",
                    message: "one job per consumer repo, in the campaign's order".into(),
                });
            }
            let spent = sqlx::query_scalar!(
                r#"SELECT coalesce(sum(e.cost_usd), 0) AS "spent!"
                   FROM ledger_events e JOIN jobs j ON j.ledger_key = e.ledger_key
                   WHERE j.id = $1"#,
                c.library_job_id.unwrap_or(-1),
            )
            .fetch_one(&mut *tx)
            .await?;
            let left = c.budget_usd - spent;
            if !covers(&self.budget, left, jobs.len()) {
                return Err(StoreError::BudgetSpent(format!(
                    "the campaign's budget: ${left:.2} left of ${:.2} does not cover {} \
                     consumer jobs at their cap of ${:.2} each",
                    c.budget_usd,
                    jobs.len(),
                    self.budget.job_reserve_usd
                )));
            }
            let mut queued = Vec::with_capacity(jobs.len());
            for job in jobs {
                let detail = serde_json::json!({ "campaign": id.0 });
                let (job_id, delivered) =
                    queue_in(&mut tx, &self.budget, actor, detail, job).await?;
                if matches!(delivered, Delivered::Duplicate) {
                    continue;
                }
                sqlx::query!(
                    "UPDATE upgrade_campaign_consumers SET job_id = $3
                     WHERE campaign_id = $1 AND repo_id = $2",
                    id.0,
                    job.repo_id.0,
                    job_id.0,
                )
                .execute(&mut *tx)
                .await?;
                queued.push(job_id.0);
            }
            sqlx::query!(
                "UPDATE upgrade_campaigns
                 SET state = 'fanned_out', published_by = $2, published_at = now()
                 WHERE id = $1",
                id.0,
                actor.name,
            )
            .execute(&mut *tx)
            .await?;
            audit::record(
                &mut tx,
                actor,
                "campaign.publish",
                Target {
                    repo: Some(RepoId(c.library_repo_id)),
                    job: c.library_job_id.map(JobId),
                },
                serde_json::json!({ "campaign": id.0, "jobs": queued }),
            )
            .await?;
            Ok::<_, StoreError>(tx::Done::Commit(()))
        }
        .await;
        tx::end(tx, work).await?;
        self.campaign(id)
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("campaign {}", id.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(consumers: Vec<i64>, library_recipe: Option<&str>, budget_usd: f64) -> NewCampaign {
        NewCampaign {
            name: "money 2".into(),
            library_repo: RepoId(1),
            library_recipe: library_recipe.map(str::to_owned),
            library: "shared-money".into(),
            from_version: "1".into(),
            to_version: "2.0".into(),
            recipe: "shared-money-2".into(),
            consumers: consumers.into_iter().map(RepoId).collect(),
            budget_usd,
        }
    }

    #[test]
    fn the_ceiling_covers_every_job_at_its_cap() {
        let rules = BudgetRules {
            job_reserve_usd: 4.0,
            ..BudgetRules::default()
        };
        assert!(check(&new(vec![2, 3, 4], None, 12.0), &rules).is_ok());
        // A library job is one more.
        let err = check(&new(vec![2, 3, 4], Some("lib-2"), 12.0), &rules).unwrap_err();
        assert!(err.to_string().contains("does not cover 4 jobs"), "{err}");
        assert!(check(&new(vec![2, 3, 4], Some("lib-2"), 16.0), &rules).is_ok());
        for bad in [
            new(vec![], None, 12.0),
            new(vec![2, 2], None, 12.0),
            new(vec![1, 2], None, 12.0),
            new(vec![2], None, f64::NAN),
            new(vec![2], None, 0.0),
        ] {
            assert!(check(&bad, &rules).is_err(), "{bad:?}");
        }
    }
}

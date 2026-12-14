//! Cross-repo upgrade campaigns (#757, ADR 0020 Decision 3), as the server
//! starts them: a library's release rolled out to the repos that use it.
//!
//! 1. A maintainer makes the campaign. With a library recipe, the library
//!    repo's own `upgrade` job is queued with it; otherwise people make the
//!    library's PR.
//! 2. When that PR is merged its forge says so (the `PrMerged` webhook), and
//!    the campaign shows the library as merged. aegis never merges.
//! 3. A maintainer says the release is published, which aegis never does
//!    either: one `upgrade` job per consumer repo is queued, each with its
//!    own worktree, gate and PR, under the campaign's budget ceiling. One
//!    failing stops none of the others.

use aegis_ledger::IssueId;
use aegis_lifecycle::Modes;
use aegis_store::{
    Campaign, CampaignId, Job, JobId, NewCampaign, NewJob, RepoId, RepoRole, Store, StoreError,
};
use serde::{Deserialize, Serialize};

use crate::api::default_ledger_key;
use crate::auth::Access;
use crate::upgrade_job::{UpgradeTarget, approved_recipe, upgrade_job};

/// What a maintainer asks for.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignRequest {
    pub name: String,
    pub library_repo: i64,
    /// The library repo's own recipe; absent when people make its PR.
    #[serde(default)]
    pub library_recipe: Option<String>,
    /// The library: `shared-money`.
    pub library: String,
    /// The release the consumers leave: `1`.
    pub from_version: String,
    /// The release they move to: `2.0`.
    pub to_version: String,
    /// The recipe each consumer repo runs, one of its `upgrade_recipes`.
    pub recipe: String,
    pub consumers: Vec<i64>,
    pub budget_usd: f64,
}

#[derive(Debug)]
pub enum CampaignError {
    /// The request, a repo's recipes, or the caller's rights refuse it.
    Refused(String),
    Forbidden(RepoId),
    Store(StoreError),
}

/// What the API answers a campaign it refuses.
impl From<CampaignError> for crate::api::ApiError {
    fn from(e: CampaignError) -> Self {
        match e {
            CampaignError::Refused(why) => crate::api::ApiError::invalid(why),
            CampaignError::Forbidden(repo) => {
                crate::api::ApiError::forbidden(repo, RepoRole::Maintainer)
            }
            CampaignError::Store(e) => crate::api::ApiError::from(e),
        }
    }
}

impl From<StoreError> for CampaignError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl CampaignRequest {
    fn new_campaign(&self) -> Result<NewCampaign, CampaignError> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            return Err(CampaignError::Refused("name: 1 to 100 characters".into()));
        }
        let library_recipe = self
            .library_recipe
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_owned);
        let campaign = NewCampaign {
            name: name.to_owned(),
            library_repo: RepoId(self.library_repo),
            library_recipe,
            library: self.library.trim().to_owned(),
            from_version: self.from_version.trim().to_owned(),
            to_version: self.to_version.trim().to_owned(),
            recipe: self.recipe.trim().to_owned(),
            consumers: self.consumers.iter().copied().map(RepoId).collect(),
            budget_usd: self.budget_usd,
        };
        // Every word goes in a job's ref: checked once here.
        consumer_target(&campaign, 0)
            .check()
            .map_err(CampaignError::Refused)?;
        if let Some(target) = library_target(&campaign) {
            target.check().map_err(CampaignError::Refused)?;
        }
        Ok(campaign)
    }
}

/// The library repo's own job: its recipe, from the release to the next.
fn library_target(c: &NewCampaign) -> Option<UpgradeTarget> {
    c.library_recipe.as_ref().map(|recipe| UpgradeTarget {
        recipe: recipe.clone(),
        product: c.library.clone(),
        cycle: c.from_version.clone(),
        version: c.to_version.clone(),
        campaign: None,
    })
}

/// A consumer's job, which names the campaign.
fn consumer_target(c: &NewCampaign, id: i64) -> UpgradeTarget {
    UpgradeTarget {
        recipe: c.recipe.clone(),
        product: c.library.clone(),
        cycle: c.from_version.clone(),
        version: c.to_version.clone(),
        campaign: (id > 0).then_some(id),
    }
}

fn as_new(c: &Campaign) -> NewCampaign {
    NewCampaign {
        name: c.name.clone(),
        library_repo: c.library_repo,
        library_recipe: c.library_recipe.clone(),
        library: c.library.clone(),
        from_version: c.from_version.clone(),
        to_version: c.to_version.clone(),
        recipe: c.recipe.clone(),
        consumers: c.consumers.iter().map(|x| x.repo).collect(),
        budget_usd: c.budget_usd,
    }
}

/// A consumer's job. Every consumer's job has the same ref, so its ledger
/// key names its repo: ledger keys are one per job across all repos.
fn consumer_job(repo: RepoId, target: &UpgradeTarget) -> Result<NewJob, String> {
    let job = upgrade_job(repo, target)?;
    let key = default_ledger_key(&format!("repo-{} {}", repo.0, job.issue_ref));
    Ok(NewJob {
        ledger_key: IssueId::parse(key).map_err(|e| e.to_string())?,
        ..job
    })
}

/// Refused unless `access` maintains every repo of the campaign.
fn maintains_all(access: &Access, repos: &[RepoId]) -> Result<(), CampaignError> {
    match repos
        .iter()
        .find(|r| !access.can(**r, RepoRole::Maintainer))
    {
        Some(repo) => Err(CampaignError::Forbidden(*repo)),
        None => Ok(()),
    }
}

/// Refused unless `repo` approved the recipe `name`, as its worker will
/// read it.
async fn check_recipe(
    store: &Store,
    modes: Option<&Modes>,
    repo_id: RepoId,
    name: &str,
) -> Result<(), CampaignError> {
    let modes = modes.ok_or_else(|| {
        CampaignError::Refused(
            "this server has no repo configuration to read the repos' upgrade recipes from".into(),
        )
    })?;
    let repo = store
        .repo(repo_id)
        .await?
        .ok_or_else(|| CampaignError::Refused(format!("no repo with id {}", repo_id.0)))?;
    let recipes = modes
        .run_config(&repo)
        .map_err(|e| CampaignError::Refused(e.to_string()))?
        .repo
        .upgrade_recipes;
    approved_recipe(&recipes, Some(name))
        .map(|_| ())
        .map_err(|why| CampaignError::Refused(format!("repo {}: {why}", repo.slug)))
}

/// Makes the campaign `req` asks for, by `access`, and queues the library
/// repo's job when it names a recipe. Every consumer repo must have
/// approved the consumers' recipe, and the library repo its own.
pub async fn create_campaign(
    store: &Store,
    modes: Option<&Modes>,
    access: &Access,
    req: &CampaignRequest,
) -> Result<Campaign, CampaignError> {
    let new = req.new_campaign()?;
    let repos: Vec<RepoId> = std::iter::once(new.library_repo)
        .chain(new.consumers.iter().copied())
        .collect();
    maintains_all(access, &repos)?;
    for repo in &new.consumers {
        check_recipe(store, modes, *repo, &new.recipe).await?;
    }
    let library_job = match library_target(&new) {
        Some(target) => {
            check_recipe(store, modes, new.library_repo, &target.recipe).await?;
            Some(upgrade_job(new.library_repo, &target).map_err(CampaignError::Refused)?)
        }
        None => None,
    };
    Ok(store
        .create_campaign_by(&new, library_job.as_ref(), &access.actor)
        .await?)
}

/// A maintainer of every repo of campaign `id` says its library is merged
/// and published: one `upgrade` job per consumer repo is queued.
pub async fn publish_campaign(
    store: &Store,
    access: &Access,
    id: CampaignId,
) -> Result<Campaign, CampaignError> {
    let campaign = store
        .campaign(id)
        .await?
        .ok_or_else(|| CampaignError::Store(StoreError::NotFound(format!("campaign {}", id.0))))?;
    maintains_all(access, &campaign.repos())?;
    let new = as_new(&campaign);
    let target = consumer_target(&new, id.0);
    let jobs = campaign
        .consumers
        .iter()
        .map(|c| consumer_job(c.repo, &target))
        .collect::<Result<Vec<NewJob>, String>>()
        .map_err(CampaignError::Refused)?;
    Ok(store.fan_out_campaign_by(id, &jobs, &access.actor).await?)
}

/// A merged PR: the campaigns whose library job opened it now wait for a
/// person to say the release is published. Never fails the delivery.
pub async fn library_merged(store: &Store, pr_url: &str) {
    match store.campaign_library_merged(pr_url).await {
        Ok(ids) => {
            for id in ids {
                tracing::info!(
                    campaign = id.0,
                    pr_url,
                    "the library's PR of an upgrade campaign was merged"
                );
            }
        }
        Err(e) => tracing::warn!(error = %e, pr_url, "marking upgrade campaigns merged"),
    }
}

/// Whether `access` may see campaign `c`: a viewer of its library repo.
pub fn can_view(access: &Access, c: &Campaign) -> bool {
    access.can(c.library_repo, RepoRole::Viewer)
}

/// A campaign's job, as its page and the API show it.
#[derive(Debug, Clone, Serialize)]
pub struct JobBrief {
    pub id: i64,
    pub status: &'static str,
    pub outcome: Option<aegis_ledger::Outcome>,
    pub pr_url: Option<String>,
    pub reason: Option<String>,
}

impl From<Job> for JobBrief {
    fn from(j: Job) -> Self {
        Self {
            id: j.id.0,
            status: j.status.as_str(),
            outcome: j.outcome,
            pr_url: j.pr_url,
            reason: j.reason,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ConsumerView {
    pub repo_id: i64,
    pub repo: String,
    pub job: Option<JobBrief>,
}

/// A campaign and where each of its jobs is.
#[derive(Debug, Clone, Serialize)]
pub struct CampaignView {
    pub id: i64,
    pub name: String,
    pub state: &'static str,
    pub library: String,
    pub from_version: String,
    pub to_version: String,
    pub recipe: String,
    pub library_repo_id: i64,
    pub library_repo: String,
    pub library_recipe: Option<String>,
    pub library_job: Option<JobBrief>,
    pub consumers: Vec<ConsumerView>,
    pub budget_usd: f64,
    pub spent_usd: f64,
    pub created_by: String,
    pub created_at: String,
    pub library_merged_at: Option<String>,
    pub published_by: Option<String>,
    pub published_at: Option<String>,
}

async fn brief(store: &Store, job: Option<JobId>) -> Result<Option<JobBrief>, StoreError> {
    Ok(match job {
        Some(id) => store.job(id).await?.map(JobBrief::from),
        None => None,
    })
}

async fn slug(store: &Store, repo: RepoId) -> Result<String, StoreError> {
    Ok(store
        .repo(repo)
        .await?
        .map_or_else(|| format!("repo {}", repo.0), |r| r.slug))
}

/// `c` with its jobs and what they spent.
pub async fn view(store: &Store, c: Campaign) -> Result<CampaignView, StoreError> {
    let mut consumers = Vec::with_capacity(c.consumers.len());
    for consumer in &c.consumers {
        consumers.push(ConsumerView {
            repo_id: consumer.repo.0,
            repo: slug(store, consumer.repo).await?,
            job: brief(store, consumer.job).await?,
        });
    }
    Ok(CampaignView {
        id: c.id.0,
        state: c.state.as_str(),
        library_repo_id: c.library_repo.0,
        library_repo: slug(store, c.library_repo).await?,
        library_job: brief(store, c.library_job).await?,
        spent_usd: store.campaign_spent(c.id).await?,
        created_at: crate::when::rfc3339(c.created_at),
        library_merged_at: c.library_merged_at.map(crate::when::rfc3339),
        published_at: c.published_at.map(crate::when::rfc3339),
        consumers,
        name: c.name,
        library: c.library,
        from_version: c.from_version,
        to_version: c.to_version,
        recipe: c.recipe,
        library_recipe: c.library_recipe,
        budget_usd: c.budget_usd,
        created_by: c.created_by,
        published_by: c.published_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> CampaignRequest {
        CampaignRequest {
            name: " money 2 ".into(),
            library_repo: 1,
            library_recipe: Some(" ".into()),
            library: "shared-money".into(),
            from_version: "1".into(),
            to_version: "2.0".into(),
            recipe: "shared-money-2".into(),
            consumers: vec![2, 3, 4],
            budget_usd: 12.0,
        }
    }

    #[test]
    fn a_blank_library_recipe_means_people_make_its_pr() {
        let new = req().new_campaign().unwrap();
        assert_eq!(new.name, "money 2");
        assert_eq!(new.library_recipe, None);
        assert!(library_target(&new).is_none());
    }

    #[test]
    fn each_consumer_job_names_its_campaign() {
        let new = req().new_campaign().unwrap();
        let target = consumer_target(&new, 9);
        let (cart, refund) = (
            consumer_job(RepoId(3), &target).unwrap(),
            consumer_job(RepoId(4), &target).unwrap(),
        );
        assert_eq!(
            cart.issue_ref,
            "upgrade:shared-money-2 shared-money 1 2.0 campaign-9"
        );
        assert_eq!(cart.issue_ref, refund.issue_ref);
        // One ledger per job, though they share the ref.
        assert!(
            cart.ledger_key.as_str().starts_with("REPO-3-UPGRADE"),
            "{:?}",
            cart.ledger_key
        );
        assert_ne!(cart.ledger_key, refund.ledger_key);
    }

    #[test]
    fn a_word_that_cannot_go_in_a_ref_is_refused() {
        for bad in [
            CampaignRequest {
                library: "shared money".into(),
                ..req()
            },
            CampaignRequest {
                library_recipe: Some("-rf".into()),
                ..req()
            },
            CampaignRequest {
                name: "  ".into(),
                ..req()
            },
        ] {
            assert!(
                matches!(bad.new_campaign(), Err(CampaignError::Refused(_))),
                "{bad:?}"
            );
        }
    }
}

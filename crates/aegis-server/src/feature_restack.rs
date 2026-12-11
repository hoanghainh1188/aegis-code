//! Stacked feature PRs kept on the part below them (#702, ADR 0019 §5), as
//! the server starts them: when a part's branch changes (a review round, a
//! person's push) or its PR is merged, a `restack` job moves the parts above
//! it, and here is what that job moves.

use std::collections::BTreeSet;

use aegis_ledger::Outcome;
use aegis_lifecycle::IssueInput;
use aegis_lifecycle::{FeatureDeliveryMode, FeaturePlan, FeatureRestack, StackedPart};
use aegis_store::{Actor, Delivered, Job, JobId, JobStatus, Repo, Store, StoreError};

use crate::feature_gate::{TaskError, delivery};

/// The agent branch of `job`.
fn branch_of(job: &Job) -> String {
    format!("agent/{}", job.ledger_key.as_str().to_ascii_lowercase())
}

/// The approved plan of the feature `parent` planned, if it is delivered
/// as stacked PRs; `None` otherwise.
async fn stacked_plan(store: &Store, parent: JobId) -> Result<Option<FeaturePlan>, TaskError> {
    let (Some(kept), Some(approval)) = (
        store.feature_plan(parent).await?,
        store.approval(parent).await?,
    ) else {
        return Ok(None);
    };
    let plan: FeaturePlan = serde_json::from_value(kept.plan).map_err(|e| {
        TaskError::Refused(format!(
            "the kept plan of job {} cannot be read: {e}",
            parent.0
        ))
    })?;
    Ok(
        (delivery(&plan, approval.delivery_mode) == FeatureDeliveryMode::StackedPrs)
            .then_some(plan),
    )
}

/// Queues a restack of the parts stacked above `below` after its branch
/// changed or, with `merged_head`, its PR was merged from that commit.
/// `None` when `below` is no part of a feature delivered as stacked PRs,
/// or no part above it opened its PR yet.
pub async fn queue_above(
    store: &Store,
    below: &Job,
    merged_head: Option<&str>,
    actor: &Actor,
) -> Result<Option<Delivered>, TaskError> {
    let Some(parent) = store.job_links(below.id).await?.parent else {
        return Ok(None);
    };
    if stacked_plan(store, parent).await?.is_none() {
        return Ok(None);
    }
    Ok(store.queue_restack(below.id, merged_head, actor).await?)
}

/// What the `restack` job `job` moves, onto `base` when the part below the
/// stack was merged and no open part is under it; `None` for any other job.
pub async fn restack_task(
    store: &Store,
    job: &Job,
    base: &str,
) -> Result<Option<FeatureRestack>, TaskError> {
    let Some(restack) = store.restack_of(job.id).await? else {
        return Ok(None);
    };
    let refuse = |why: String| TaskError::Refused(format!("restack {}: {why}", job.id.0));
    let Some(plan) = stacked_plan(store, restack.parent).await? else {
        return Err(refuse(format!(
            "the feature of job {} is not delivered as stacked PRs",
            restack.parent.0
        )));
    };
    let below = store
        .job(restack.below)
        .await?
        .ok_or_else(|| refuse(format!("job {} is gone", restack.below.0)))?;
    let onto = match restack.merged_head {
        None => branch_of(&below),
        Some(_) => open_part_under(store, &below, restack.parent)
            .await?
            .map_or_else(|| base.to_owned(), |j| branch_of(&j)),
    };
    let parts = parts_above(store, &below, restack.parent)
        .await
        .map_err(|e| match e {
            TaskError::Refused(why) => refuse(why),
            other => other,
        })?;
    Ok(Some(FeatureRestack {
        plan,
        onto,
        merged_head: restack.merged_head,
        parts,
    }))
}

/// The nearest part under `merged`, the feature `parent` planned, whose PR
/// is not merged: what the PR above `merged` goes on now. `None` when
/// every part under it is merged: the main branch.
async fn open_part_under(
    store: &Store,
    merged: &Job,
    parent: JobId,
) -> Result<Option<Job>, StoreError> {
    let gone: BTreeSet<JobId> = store.merged_parts(parent).await?.into_iter().collect();
    let mut at = merged.id;
    for _ in 0..aegis_store::MAX_SUB_JOBS {
        let Some(&under) = store.job_links(at).await?.depends_on.last() else {
            return Ok(None);
        };
        if !gone.contains(&under) {
            return store.job(under).await;
        }
        at = under;
    }
    Ok(None)
}

/// The parts stacked above `below` whose PR is open, bottom first: one at
/// each level, up to the first that has not opened its PR yet. A part
/// merged into the one under it is passed over: the part above it was
/// moved onto that one when it was merged.
async fn parts_above(
    store: &Store,
    below: &Job,
    parent: JobId,
) -> Result<Vec<StackedPart>, TaskError> {
    let merged: BTreeSet<JobId> = store.merged_parts(parent).await?.into_iter().collect();
    let mut parts = Vec::new();
    let mut level = 0;
    for (depth, job) in store.stacked_above(below.id).await? {
        if depth == level {
            return Err(TaskError::Refused(format!(
                "two parts go on one at level {depth} above job {}: not a stack",
                below.id.0
            )));
        }
        level = depth;
        if job.status != JobStatus::Done || job.outcome != Some(Outcome::PrOpened) {
            break;
        }
        if merged.contains(&job.id) {
            continue;
        }
        let Some(sub_job) = store.plan_key(job.id).await? else {
            return Err(TaskError::Refused(format!(
                "job {} is no part of the plan",
                job.id.0
            )));
        };
        parts.push(StackedPart {
            sub_job,
            branch: branch_of(&job),
            pr_url: job.pr_url,
        });
    }
    Ok(parts)
}

/// The issue of the `restack` job `job` of `repo`: no agent reads it; its
/// ledger is the restack's.
pub fn restack_issue(job: &Job, repo: &Repo) -> IssueInput {
    IssueInput {
        cve: None,
        upgrade: None,
        id: job.ledger_key.as_str().to_owned(),
        title: format!("Stacked PRs of {} kept on the part below", repo.slug),
        body: format!(
            "The feature's stacked PRs moved onto the part below them, which changed or was \
             merged (#702): {}.",
            job.issue_ref
        ),
        url: repo.url.clone(),
        base: None,
        hidden: None,
        kind: None,
        source: Some("restack".into()),
        memory: String::new(),
    }
}

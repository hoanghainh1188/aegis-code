//! Where a job's lanes are found (#833): those waiting on an approval or
//! a person, read before the attempt checks how the job last ended, and
//! those found once its clone is up to date.

use super::*;

impl LifecycleRunner {
    /// The lanes waiting on someone: a plan waiting for approval goes on
    /// under its ledger when it was sent back (#677), or when every part
    /// of its feature is merged and its one PR is next (#678); a shadow
    /// job's PR is asked for by a person (#699), from what it kept.
    pub(super) async fn waiting_lanes(&self, job: &Job) -> Result<Candidates, Attempt> {
        let revision = match job.source {
            JobSource::Review => None,
            _ => self.pending_revision(job).await?,
        };
        let delivery = match (job.source, &revision) {
            (JobSource::Review, _) | (_, Some(_)) => None,
            _ => crate::feature_gate::feature_delivery(&self.store, job)
                .await
                .map_err(task_error)?,
        };
        let shadow = match job.publish_of {
            Some(of) => Some(self.shadow_patch(of).await?),
            None => None,
        };
        Ok(Candidates {
            revision,
            delivery,
            shadow,
            ..Candidates::default()
        })
    }

    /// The lanes found once the clone is up to date: the stacked PRs a
    /// restack moves (#702), and a review round's PR (#243).
    pub(super) async fn found_lanes(
        &self,
        job: &Job,
        config: &aegis_lifecycle::RunConfig,
        github: &TokenSource,
        waiting: Candidates,
    ) -> Result<Candidates, Attempt> {
        let restack = match job.source {
            JobSource::Restack => Some(
                crate::feature_restack::restack_task(&self.store, job, &config.repo.base)
                    .await
                    .map_err(task_error)?
                    .ok_or_else(|| Attempt::Rejected("a restack of no stack".into()))?,
            ),
            _ => None,
        };
        let round = match job.source {
            JobSource::Review => {
                let token = use_token(github, TokenUse::ReviewEdits).await?;
                Some(self.review_round(job, config, &token).await?)
            }
            _ => None,
        };
        Ok(Candidates {
            restack,
            round,
            ..waiting
        })
    }

    /// What shadow job `of` kept to open its PR from (#699): the answer
    /// and base in its ledger, its whole patch in the store. `Rejected`
    /// with why when it kept no such thing.
    pub(super) async fn shadow_patch(
        &self,
        of: JobId,
    ) -> Result<aegis_lifecycle::ShadowPatch, Attempt> {
        let infra = |e: aegis_store::StoreError| Attempt::Infra(e.to_string());
        let shadow = self
            .store
            .job(of)
            .await
            .map_err(infra)?
            .ok_or_else(|| Attempt::Rejected(format!("no shadow job {}", of.0)))?;
        let events = self
            .ledger
            .events(&shadow.ledger_key)
            .await
            .map_err(|e| Attempt::Infra(e.to_string()))?;
        let kept = IssueRecord::from_events(shadow.ledger_key.clone(), &events)
            .shadow_kept
            .ok_or_else(|| {
                Attempt::Rejected(format!(
                    "shadow job {} kept no answer to open a PR from",
                    of.0
                ))
            })?;
        let patch = self.store.patch(of).await.map_err(infra)?;
        match patch {
            Some(p) if !p.truncated => Ok(aegis_lifecycle::ShadowPatch { kept, diff: p.diff }),
            _ => Err(Attempt::Rejected(format!(
                "shadow job {} kept no whole patch to open a PR from",
                of.0
            ))),
        }
    }

    /// The revision `job`'s plan was sent back for (#677), if one is asked
    /// for and not written yet: the plan it replaces and the feedback.
    pub(super) async fn pending_revision(
        &self,
        job: &Job,
    ) -> Result<Option<aegis_lifecycle::FeatureRevision>, Attempt> {
        let infra = |e: aegis_store::StoreError| Attempt::Infra(e.to_string());
        let Some(asked) = self.store.revision_request(job.id).await.map_err(infra)? else {
            return Ok(None);
        };
        let Some(kept) = self.store.feature_plan(job.id).await.map_err(infra)? else {
            return Err(Attempt::Rejected(format!(
                "job {} was sent back for revision but keeps no plan",
                job.id.0
            )));
        };
        let next = asked.revision + 1;
        if next <= kept.revision {
            return Ok(None);
        }
        let previous = serde_json::from_value(kept.plan).map_err(|e| {
            Attempt::Rejected(format!(
                "the kept plan of job {} cannot be read: {e}",
                job.id.0
            ))
        })?;
        Ok(Some(aegis_lifecycle::FeatureRevision {
            previous,
            feedback: asked.feedback,
            revision: u32::try_from(next).unwrap_or(u32::MAX),
        }))
    }

    /// What `job` runs when it is a sub-job of an approved feature (#678),
    /// as [`crate::feature_gate::sub_job_task`] finds it.
    pub(super) async fn feature_task(
        &self,
        job: &Job,
    ) -> Result<Option<aegis_lifecycle::FeatureTask>, Attempt> {
        crate::feature_gate::sub_job_task(&self.store, job)
            .await
            .map_err(task_error)
    }

    /// A review round's PR (#243): the job that opened it, and the PR as
    /// it is now with its notes. Only a PR of the repo's fork, from an
    /// open `agent/*` branch of it; GitHub issues for now.
    pub(super) async fn review_round(
        &self,
        job: &Job,
        config: &aegis_lifecycle::RunConfig,
        token: &str,
    ) -> Result<(Job, ReviewRound), Attempt> {
        let root = self
            .store
            .review_root(job)
            .await
            .map_err(|e| Attempt::Infra(e.to_string()))?
            .ok_or_else(|| Attempt::Rejected("a review round of no job".into()))?;
        if !matches!(
            root.source,
            JobSource::Github | JobSource::Cli | JobSource::Gitlab | JobSource::Ci
        ) {
            return Err(Attempt::Rejected(format!(
                "review rounds are for GitHub, GitLab and CLI jobs; job {} is a `{}` job",
                root.id.0,
                root.source.as_str()
            )));
        }
        if token.is_empty() {
            return Err(Attempt::Rejected(
                "a review round pushes to the PR: `open_prs` is off".into(),
            ));
        }
        let fork = &config.repo.fork;
        let not_the_forks = || {
            Attempt::Rejected(format!(
                "`{}` is not a PR or MR of the fork {}",
                job.issue_ref,
                fork.path()
            ))
        };
        let read = match fork.platform {
            ForkPlatform::GitHub => {
                let (owner, name, number) =
                    parse_issue_ref(&job.issue_ref).map_err(Attempt::Rejected)?;
                if !(owner.eq_ignore_ascii_case(&fork.owner)
                    && name.eq_ignore_ascii_case(&fork.name))
                {
                    return Err(not_the_forks());
                }
                ReviewRound::from_github(&fork.api, &owner, &name, number, token).await
            }
            // `group/sub/project!iid` (#254).
            ForkPlatform::GitLab => {
                let (project, iid) = job.issue_ref.rsplit_once('!').ok_or_else(not_the_forks)?;
                let iid: u64 = iid.parse().map_err(|_| not_the_forks())?;
                if !project.eq_ignore_ascii_case(&fork.path()) {
                    return Err(not_the_forks());
                }
                ReviewRound::from_gitlab(&fork.api, project, iid, token).await
            }
            // `project/repo#id` (#636).
            ForkPlatform::AzureDevOps => {
                let (project, repo, id) =
                    parse_issue_ref(&job.issue_ref).map_err(Attempt::Rejected)?;
                if !(project.eq_ignore_ascii_case(&fork.owner)
                    && repo.eq_ignore_ascii_case(&fork.name))
                {
                    return Err(not_the_forks());
                }
                ReviewRound::from_azure_devops(&fork.api, &fork.owner, &fork.name, id, token).await
            }
            // `KEY/slug#id` (#635).
            ForkPlatform::BitbucketDataCenter => {
                let (project, repo, id) =
                    parse_issue_ref(&job.issue_ref).map_err(Attempt::Rejected)?;
                if !(project.eq_ignore_ascii_case(&fork.owner)
                    && repo.eq_ignore_ascii_case(&fork.name))
                {
                    return Err(not_the_forks());
                }
                ReviewRound::from_bitbucket_data_center(
                    &fork.api,
                    &fork.owner,
                    &fork.name,
                    id,
                    token,
                )
                .await
            }
            // `workspace/repo#id` (#634).
            ForkPlatform::Bitbucket => {
                let (workspace, repo, id) =
                    parse_issue_ref(&job.issue_ref).map_err(Attempt::Rejected)?;
                if !(workspace.eq_ignore_ascii_case(&fork.owner)
                    && repo.eq_ignore_ascii_case(&fork.name))
                {
                    return Err(not_the_forks());
                }
                ReviewRound::from_bitbucket(&fork.api, &fork.owner, &fork.name, id, token).await
            }
        };
        let round = read.map_err(|e| match e {
            // Closed, merged, not the agent's: no attempt changes it.
            LifecycleError::Pr(
                aegis_pr::PrError::GitHub {
                    status: 0,
                    ref message,
                }
                | aegis_pr::PrError::GitLab {
                    status: 0,
                    ref message,
                }
                | aegis_pr::PrError::Bitbucket {
                    status: 0,
                    ref message,
                }
                | aegis_pr::PrError::AzureDevOps {
                    status: 0,
                    ref message,
                },
            ) if message.starts_with("PR ") || message.starts_with("MR ") => {
                Attempt::Rejected(e.to_string())
            }
            other => Attempt::Infra(other.to_string()),
        })?;
        Ok((root, round))
    }
}

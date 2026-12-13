//! The issue a job's lane works on, read from where the job came from:
//! its GitHub, GitLab or CI source, its tracker, its Sonar batch, its CVE
//! or upgrade, or a review round's root job; then what the platform knows
//! about it added (#833).

use super::*;

impl LifecycleRunner {
    /// The issue `job` works on, as its lane reads it: a review round's
    /// root's own (`round_root`), or the job's from its source with what
    /// the platform knows about it, under the queue's source (#511).
    pub(super) async fn job_issue(
        &self,
        job: &Job,
        repo: &aegis_store::Repo,
        config: &aegis_lifecycle::RunConfig,
        github: &TokenSource,
        round_root: Option<&Job>,
    ) -> Result<IssueInput, Attempt> {
        if let Some(root) = round_root {
            // The issue the PR is for, read as its job read it.
            let read = self.source_issue(root, repo, config, github).await?;
            return Ok(IssueInput {
                id: job.ledger_key.as_str().to_owned(),
                ..read
            });
        }
        let mut issue = self.source_issue(job, repo, config, github).await?;
        if !matches!(
            job.source,
            JobSource::Cve
                | JobSource::Sonar
                | JobSource::Apm
                | JobSource::Restack
                | JobSource::Upgrade
        ) {
            self.enrich(job, repo, config, &mut issue).await;
        }
        // Preserve the PostgreSQL queue's canonical intake source (#511).
        issue.source = Some(job.source.as_str().to_owned());
        Ok(issue)
    }

    /// `job`'s issue as its source has it.
    async fn source_issue(
        &self,
        job: &Job,
        repo: &aegis_store::Repo,
        config: &aegis_lifecycle::RunConfig,
        github: &TokenSource,
    ) -> Result<IssueInput, Attempt> {
        let fork = &config.repo.fork;
        match job.source {
            JobSource::Jira | JobSource::Backlog | JobSource::Jsm | JobSource::Servicenow => {
                ticket_issue(job, repo, &self.secrets).await
            }
            JobSource::Sonar => sonar_issue(job, repo, &self.store, &self.secrets).await,
            JobSource::Gitlab => {
                let token = use_token(github, TokenUse::Read).await?;
                gitlab_issue(job, fork, &token).await
            }
            JobSource::Ci => {
                let token = use_token(github, TokenUse::Ci).await?;
                ci_issue(job, fork, &repo.default_branch, &token).await
            }
            JobSource::Cve => cve_issue(job),
            JobSource::Apm => apm_issue(job, repo, &self.store).await,
            JobSource::Deprecation => {
                crate::deprecations::deprecation_issue(job, repo, &self.store).await
            }
            JobSource::Restack => Ok(crate::feature_restack::restack_issue(job, repo)),
            JobSource::Upgrade => {
                match crate::upgrade_job::LabelUpgrade::from_ref(&job.issue_ref) {
                    // A tracker label asked for it (#815): the issue is
                    // read as a bug-fix job reads its own, untrusted.
                    Some(label) => {
                        let token = use_token(github, TokenUse::Read).await?;
                        labeled_issue(job, &label, fork, &token).await
                    }
                    None => crate::upgrade_job::upgrade_issue(job),
                }
            }
            _ => {
                let token = use_token(github, TokenUse::Read).await?;
                issue(job, &fork.api, &token).await
            }
        }
    }

    /// What the platform knows about `issue`: its APM traces, and the
    /// fixes of similar issues the repo's memory holds.
    async fn enrich(
        &self,
        job: &Job,
        repo: &aegis_store::Repo,
        config: &aegis_lifecycle::RunConfig,
        issue: &mut IssueInput,
    ) {
        enrich_with_apm(repo, &self.secrets, issue, job.created_at).await;
        let embedder = match config.model_policy() {
            Ok(policy) => crate::memory::embedder_of(&config.memory, policy, &self.secrets).await,
            Err(_) => None,
        };
        let tree = crate::memory::base_tree(&config.repo.path, &repo.default_branch).await;
        let recall = crate::memory::RecallFor {
            job: Some(job.id),
            tree: tree.as_ref(),
        };
        crate::memory::enrich_with_memory_for(
            &self.store,
            repo.id,
            issue,
            embedder.as_ref(),
            recall,
        )
        .await;
    }
}

/// A CVE job (#502): its target read back from `issue_ref` and checked
/// again, under the job's ledger key.
fn cve_issue(job: &Job) -> Result<IssueInput, Attempt> {
    let target = CveTarget::from_ref(&job.issue_ref).map_err(Attempt::Rejected)?;
    Ok(IssueInput {
        id: job.ledger_key.as_str().to_owned(),
        title: target.title(),
        body: format!(
            "Security advisory {}: raise `{}` to {}.",
            target.advisory, target.package, target.version
        ),
        url: target.url(),
        base: None,
        hidden: None,
        kind: None,
        cve: Some(target),
        upgrade: None,
        source: Some("cve".into()),
        memory: String::new(),
    })
}

/// The issue a label asked an upgrade of (#815), under the job's ledger
/// key, with the label's recipe: read from GitLab when the repo's fork is
/// there, from GitHub otherwise.
async fn labeled_issue(
    job: &Job,
    label: &crate::upgrade_job::LabelUpgrade,
    fork: &aegis_lifecycle::ForkConfig,
    token: &str,
) -> Result<IssueInput, Attempt> {
    let on_gitlab = fork.platform == ForkPlatform::GitLab;
    let issue_job = Job {
        issue_ref: label.issue_ref.clone(),
        source: if on_gitlab {
            JobSource::Gitlab
        } else {
            JobSource::Github
        },
        ..job.clone()
    };
    let read = if on_gitlab {
        gitlab_issue(&issue_job, fork, token).await?
    } else {
        issue(&issue_job, &fork.api, token).await?
    };
    Ok(IssueInput {
        id: job.ledger_key.as_str().to_owned(),
        upgrade: Some(label.recipe.clone()),
        ..read
    })
}

/// The issue of a GitHub or CLI job, under the job's ledger key. Jira and
/// Backlog jobs: [`ticket_issue`]; Sonar batches: [`sonar_issue`].
async fn issue(job: &Job, api: &str, token: &str) -> Result<IssueInput, Attempt> {
    if !matches!(job.source, JobSource::Github | JobSource::Cli) {
        return Err(Attempt::Rejected(format!(
            "no connector for `{}` jobs yet",
            job.source.as_str()
        )));
    }
    let (owner, name, number) = parse_issue_ref(&job.issue_ref).map_err(Attempt::Rejected)?;
    let token = Some(token).filter(|t| !t.is_empty());
    let issue = IssueInput::from_github(api, &owner, &name, number, token)
        .await
        .map_err(|e| Attempt::Infra(e.to_string()))?;
    Ok(IssueInput {
        id: job.ledger_key.as_str().to_owned(),
        ..issue
    })
}

/// The failed GitHub Actions run of a `ci` job (#250), under the job's
/// ledger key. A run that did not fail, or ran on another branch, is
/// `Rejected`: no attempt changes it.
async fn ci_issue(
    job: &Job,
    fork: &aegis_lifecycle::ForkConfig,
    branch: &str,
    token: &str,
) -> Result<IssueInput, Attempt> {
    let read = match parse_pipeline_ref(&job.issue_ref) {
        // A GitLab pipeline (#253), read from the fork's GitLab.
        Some((project, id)) => {
            if fork.platform != ForkPlatform::GitLab {
                return Err(Attempt::Rejected(
                    "a GitLab pipeline needs the repo's fork on GitLab".into(),
                ));
            }
            IssueInput::from_gitlab_pipeline(&fork.api, project, id, branch, token).await
        }
        None => {
            let (owner, name, run_id) = parse_run_ref(&job.issue_ref).map_err(Attempt::Rejected)?;
            IssueInput::from_github_run(&fork.api, &owner, &name, run_id, branch, token).await
        }
    };
    let issue = read.map_err(|e| match e {
        LifecycleError::Issue(why) => Attempt::Rejected(why),
        LifecycleError::Pr(
            aegis_pr::PrError::GitHub { status: 404, .. }
            | aegis_pr::PrError::GitLab {
                status: 401 | 403 | 404,
                ..
            },
        ) => Attempt::Rejected(e.to_string()),
        other => Attempt::Infra(other.to_string()),
    })?;
    Ok(IssueInput {
        id: job.ledger_key.as_str().to_owned(),
        ..issue
    })
}

/// The GitLab issue of a `gitlab` job (`group/sub/project#iid`, #252),
/// under the job's ledger key, read with the fork's token from the fork's
/// GitLab: the repo's fork must be on GitLab.
async fn gitlab_issue(
    job: &Job,
    fork: &aegis_lifecycle::ForkConfig,
    token: &str,
) -> Result<IssueInput, Attempt> {
    if fork.platform != ForkPlatform::GitLab {
        return Err(Attempt::Rejected(
            "a GitLab issue needs the repo's fork on GitLab (`fork.platform = \"gitlab\"`)".into(),
        ));
    }
    let bad = || Attempt::Rejected(format!("`{}` is not group/project#iid", job.issue_ref));
    let (project, iid) = job.issue_ref.rsplit_once('#').ok_or_else(bad)?;
    let iid: u64 = iid.parse().map_err(|_| bad())?;
    let issue = IssueInput::from_gitlab(&fork.api, project, iid, token)
        .await
        .map_err(|e| match e {
            // No such issue, no access, or not a project path: no attempt
            // changes it. A GitLab that cannot be reached may come back.
            LifecycleError::Pr(aegis_pr::PrError::GitLab {
                status,
                ref message,
            }) if matches!(status, 401 | 403 | 404) || message.contains("not a project path") => {
                Attempt::Rejected(e.to_string())
            }
            other => Attempt::Infra(other.to_string()),
        })?;
    Ok(IssueInput {
        id: job.ledger_key.as_str().to_owned(),
        ..issue
    })
}

/// `group/sub/project/-/pipelines/<id>`, as the webhook builds it for a
/// GitLab pipeline (#253).
pub(crate) fn parse_pipeline_ref(text: &str) -> Option<(&str, u64)> {
    let (project, id) = text.trim().split_once("/-/pipelines/")?;
    Some((project, id.parse().ok()?)).filter(|(p, _)| p.contains('/'))
}

/// `owner/repo/actions/runs/<id>`, as the webhook builds it.
pub(crate) fn parse_run_ref(text: &str) -> Result<(String, String, u64), String> {
    let bad = || format!("`{text}` is not owner/repo/actions/runs/<id>");
    let parts: Vec<&str> = text.trim().split('/').collect();
    let [owner, name, "actions", "runs", id] = parts.as_slice() else {
        return Err(bad());
    };
    let id = id.parse().map_err(|_| bad())?;
    if owner.is_empty() || name.is_empty() {
        return Err(bad());
    }
    Ok(((*owner).to_owned(), (*name).to_owned(), id))
}

/// `owner/repo#number`.
pub(crate) fn parse_issue_ref(text: &str) -> Result<(String, String, u64), String> {
    let bad = || format!("`{text}` is not owner/repo#number");
    let (repo, number) = text.trim().split_once('#').ok_or_else(bad)?;
    let (owner, name) = repo.split_once('/').ok_or_else(bad)?;
    let number = number.parse().map_err(|_| bad())?;
    if owner.is_empty() || name.is_empty() {
        return Err(bad());
    }
    Ok((owner.to_owned(), name.to_owned(), number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_refs_keep_their_subgroups() {
        assert_eq!(
            parse_pipeline_ref("acme/platform/app/-/pipelines/9"),
            Some(("acme/platform/app", 9))
        );
        for bad in [
            "acme/app/actions/runs/9",
            "app/-/pipelines/9",
            "acme/app/-/pipelines/x",
        ] {
            assert_eq!(parse_pipeline_ref(bad), None, "{bad}");
        }
    }

    #[test]
    fn run_refs_are_owner_repo_actions_runs_id() {
        assert_eq!(
            parse_run_ref("typst/typst/actions/runs/77").unwrap(),
            ("typst".into(), "typst".into(), 77)
        );
        for bad in [
            "typst/typst#77",
            "typst/typst/actions/runs/x",
            "/x/actions/runs/1",
            "a/b/actions/jobs/1",
        ] {
            assert!(parse_run_ref(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn issue_refs_are_owner_repo_number() {
        assert_eq!(
            parse_issue_ref("typst/typst#12").unwrap(),
            ("typst".into(), "typst".into(), 12)
        );
        for bad in ["typst#12", "typst/typst", "/typst#1", "a/b#x"] {
            assert!(parse_issue_ref(bad).is_err(), "{bad}");
        }
    }
}

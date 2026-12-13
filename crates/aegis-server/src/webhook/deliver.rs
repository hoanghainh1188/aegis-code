//! A verified delivery's way to a job (#826), one step after the other:
//! read what it asks for, hand the kinds that make no issue job to their
//! handlers, find its repo, check who opened the issue, then queue the job
//! within the repo's budget.

use std::ops::ControlFlow::{self, Break, Continue};

use super::*;

/// A step of the way: go on with its value, or stop with the answer.
type Step<T> = ControlFlow<Handled, T>;

/// What the delivery `at` asks for, `wanted`, answered: an issue job
/// queued, refused or ignored, or the answer of the kind's own handler.
pub(super) async fn deliver(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    wanted: Result<Wanted, Skip>,
) -> Handled {
    let wanted = match understood(at.delivery, wanted) {
        Continue(wanted) => wanted,
        Break(handled) => return handled,
    };
    if let Some(handled) = without_repo(hooks, at, &wanted).await {
        return handled;
    }
    let repo = match registered_repo(hooks, at, &wanted.repo_url).await {
        Continue(repo) => repo,
        Break(handled) => return handled,
    };
    if let Some(handled) = on_repo(hooks, at, &repo, &wanted).await {
        return handled;
    }
    let on_app = (at.via == Some(Via::App)).then_some(repo.tenant_id);
    if let Break(handled) = trusted_author(hooks, at, &repo, &wanted.kind, on_app).await {
        return handled;
    }
    let job_ref = match job_ref(hooks, at, &repo, &wanted, on_app).await {
        Continue(job_ref) => job_ref,
        Break(handled) => return handled,
    };
    let job_source = match job_source(at, &repo, &wanted.kind) {
        Continue(job_source) => job_source,
        Break(handled) => return handled,
    };
    enqueue(hooks, at, &repo, job_ref, job_source).await
}

/// The job `wanted` asks for; what to answer when it asks for none or
/// cannot be read.
fn understood(delivery: &str, wanted: Result<Wanted, Skip>) -> Step<Wanted> {
    match wanted {
        Ok(wanted) => Continue(wanted),
        Err(Skip::Ignored(why)) => Break(ignored(delivery, &why)),
        Err(Skip::Malformed(why)) => {
            tracing::warn!(delivery, why, "webhook delivery not understood");
            Break(malformed(why))
        }
    }
}

/// The answer to a delivery about an agent PR, whose repo is the one of
/// the job that opened it; `None` for the other kinds.
async fn without_repo(hooks: &Hooks, at: DeliveryMeta<'_>, wanted: &Wanted) -> Option<Handled> {
    let DeliveryMeta {
        source,
        via,
        delivery,
        ..
    } = at;
    Some(match &wanted.kind {
        Kind::ReviewRound { pr_url, sender } => {
            review_round(hooks, at, &wanted.issue_ref, pr_url, sender).await
        }
        Kind::PrMerged { pr_url, head_sha } => {
            let merged = Merged {
                pr_url,
                head_sha: head_sha.as_deref(),
            };
            pr_merged(hooks, source, via, delivery, merged).await
        }
        Kind::PrClosed { pr_url } => pr_closed(hooks, source, via, delivery, pr_url).await,
        _ => return None,
    })
}

/// The registered repo at `repo_url`, if the delivery came by its path
/// (#244); what to answer otherwise.
async fn registered_repo(hooks: &Hooks, at: DeliveryMeta<'_>, repo_url: &str) -> Step<Repo> {
    let delivery = at.delivery;
    let repo = match hooks.store.repo_by_remote(repo_url).await {
        Ok(Some(repo)) => repo,
        Ok(None) => return Break(ignored(delivery, "repository not registered")),
        Err(StoreError::Conflict(why)) => return Break(ignored(delivery, &why)),
        Err(e) => return Break(internal(delivery, &e)),
    };
    match off_path(hooks, at.via, &repo).await {
        None => Continue(repo),
        Some(Ok(why)) => Break(ignored_in(delivery, &why, Some(repo.id))),
        Some(Err(e)) => Break(internal(delivery, &e)),
    }
}

/// The answer to a delivery that makes no issue job on `repo`: a push, an
/// issue closed, a spike to fix, a design-gate command; `None` otherwise.
async fn on_repo(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    repo: &Repo,
    wanted: &Wanted,
) -> Option<Handled> {
    let DeliveryMeta {
        source,
        via,
        delivery,
        ..
    } = at;
    let issue_ref = wanted.issue_ref.as_str();
    Some(match &wanted.kind {
        Kind::Push { branch } => pushed(hooks, source, delivery, repo, branch).await,
        Kind::IssueClosed { closer } => {
            let closed = ClosedIssue {
                source,
                via,
                delivery,
                issue_ref,
                closer,
            };
            issue_closed(hooks, closed, repo).await
        }
        Kind::FixSpike { sender } => fix_spike(hooks, at, repo, issue_ref, sender).await,
        Kind::Approve { sender, mode } => {
            let command = GateCommand::Approve(mode.as_deref());
            design_gate(hooks, at, repo, issue_ref, sender, command).await
        }
        Kind::Revise { sender, feedback } => {
            let command = GateCommand::Revise(feedback);
            design_gate(hooks, at, repo, issue_ref, sender, command).await
        }
        _ => return None,
    })
}

/// Whether the issue's author may ask for a job, on a repo whose issue
/// trust policy is `collaborators`; what to answer when not.
async fn trusted_author(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    repo: &Repo,
    kind: &Kind,
    on_app: Option<aegis_store::TenantId>,
) -> Step<()> {
    let author = match kind {
        Kind::Issue { author } | Kind::Upgrade { author, .. } => author,
        _ => return Continue(()),
    };
    if issue_trust_policy(&repo.config) != IssueTrustPolicy::Collaborators {
        return Continue(());
    }
    let delivery = at.delivery;
    let ignored = |why: &str| ignored_in(delivery, why, Some(repo.id));
    let Some(login) = author.as_deref() else {
        tracing::info!(delivery, repo = %repo.slug, "issue labeled but author is unknown");
        return Break(ignored("the issue author is unknown"));
    };
    let allowed = match author_can_write(hooks, at.source, repo, login, on_app).await {
        Ok(allowed) => allowed,
        Err(why) => return Break(ignored(why)),
    };
    match allowed {
        Ok(true) => Continue(()),
        Ok(false) => {
            tracing::info!(delivery, ?author, repo = %repo.slug, "issue labeled but author cannot write");
            Break(ignored("the issue author cannot write to the repository"))
        }
        Err(why) => {
            tracing::warn!(delivery, why, "checking the issue author's rights");
            Break(ignored("the issue author's rights could not be checked"))
        }
    }
}

/// Whether `author` may write to `repo`, asked of its forge: GitLab by
/// user id, GitHub by login; `Err` when there is no client to ask.
async fn author_can_write(
    hooks: &Hooks,
    source: WebhookSource,
    repo: &Repo,
    author: &str,
    on_app: Option<aegis_store::TenantId>,
) -> Result<Result<bool, String>, &'static str> {
    if source == WebhookSource::Gitlab {
        let Some(notifier) = hooks.config.gitlab_notifier.as_ref() else {
            return Err("no GitLab client to check the author's rights");
        };
        let (Some(project), Ok(user_id)) = (project_path(&repo.url), author.parse::<u64>()) else {
            return Err("the repository's URL names no project");
        };
        return Ok(notifier.can_develop(project, user_id).await);
    }
    let Some(notifier) = hooks.config.notifier.as_ref() else {
        return Err("no GitHub client to check the author's rights");
    };
    let Some((owner, name)) = owner_and_name(&repo.url) else {
        return Err("the repository's URL names no owner and name");
    };
    Ok(notifier.can_write(owner, name, author, on_app).await)
}

/// The job's ref: the issue's, or the upgrade a label asked for (#815)
/// once it is checked.
async fn job_ref(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    repo: &Repo,
    wanted: &Wanted,
    on_app: Option<aegis_store::TenantId>,
) -> Step<String> {
    let Kind::Upgrade { recipe, sender, .. } = &wanted.kind else {
        return Continue(wanted.issue_ref.clone());
    };
    let asked = upgrade_label::Asked {
        source: at.source,
        delivery: at.delivery,
        issue_ref: &wanted.issue_ref,
        recipe,
        sender,
        on_app,
    };
    match upgrade_label::checked(hooks, repo, asked).await {
        Ok(job_ref) => Continue(job_ref),
        Err(why) => Break(upgrade_label::refused(at.delivery, &why, Some(repo.id))),
    }
}

/// Where the job comes from; what to answer when `kind` makes none here.
fn job_source(at: DeliveryMeta<'_>, repo: &Repo, kind: &Kind) -> Step<JobSource> {
    let ignored = |why: &str| Break(ignored_in(at.delivery, why, Some(repo.id)));
    match (kind, at.source) {
        (Kind::Upgrade { .. }, _) => Continue(JobSource::Upgrade),
        (Kind::CiFailure { branch }, _) if *branch != repo.default_branch => {
            ignored("CI failed on another branch than the default one")
        }
        (Kind::CiFailure { .. }, _) => Continue(JobSource::Ci),
        (Kind::Issue { .. }, WebhookSource::Github) => Continue(JobSource::Github),
        (Kind::Issue { .. }, WebhookSource::Gitlab) => Continue(JobSource::Gitlab),
        // Polled (`crate::tracker`), never posted here.
        (Kind::Issue { .. }, WebhookSource::Jira) => Continue(JobSource::Jira),
        (Kind::Issue { .. }, WebhookSource::Backlog) => Continue(JobSource::Backlog),
        (Kind::Issue { .. }, WebhookSource::Jsm) => Continue(JobSource::Jsm),
        (Kind::Issue { .. }, WebhookSource::Servicenow) => Continue(JobSource::Servicenow),
        // Bitbucket deliveries ask for review rounds only (#634).
        (Kind::Issue { .. }, WebhookSource::Bitbucket | WebhookSource::BitbucketDc) => {
            ignored("Bitbucket issues make no jobs")
        }
        // Service hooks ask for review rounds only (#636).
        (Kind::Issue { .. }, WebhookSource::AzureDevops) => {
            ignored("Azure DevOps work items make no jobs")
        }
        (
            Kind::ReviewRound { .. }
            | Kind::PrMerged { .. }
            | Kind::PrClosed { .. }
            | Kind::Push { .. }
            | Kind::IssueClosed { .. }
            | Kind::Approve { .. }
            | Kind::Revise { .. }
            | Kind::FixSpike { .. },
            _,
        ) => {
            unreachable!("handled by `without_repo` or `on_repo`")
        }
    }
}

/// The job `job_ref` of `repo` queued with the delivery, once: refused
/// when the repo's budget is spent, which is told on its issue.
async fn enqueue(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    repo: &Repo,
    job_ref: String,
    job_source: JobSource,
) -> Handled {
    let ledger_key = match IssueId::parse(default_ledger_key(&job_ref)) {
        Ok(key) => key,
        Err(e) => return malformed(e.to_string()),
    };
    let delivered = hooks
        .store
        .deliver_job(
            &NewDelivery {
                source: at.source,
                delivery_id: at.delivery.to_owned(),
                event: at.event.to_owned(),
            },
            &NewJob {
                repo_id: repo.id,
                issue_ref: job_ref.clone(),
                ledger_key,
                source: job_source,
                priority: None,
                sla_deadline: None,
            },
        )
        .await;
    match delivered {
        Ok(delivered) => queued(hooks, at.delivery, repo, &job_ref, delivered),
        Err(StoreError::Invalid { field, message }) => malformed(format!("{field}: {message}")),
        Err(e) => internal(at.delivery, &e),
    }
}

/// The answer to what the store made of the delivery of `issue_ref`.
fn queued(
    hooks: &Hooks,
    delivery: &str,
    repo: &Repo,
    issue_ref: &str,
    delivered: Delivered,
) -> Handled {
    match delivered {
        Delivered::Queued(job) => {
            tracing::info!(delivery, job = job.id.0, repo = %repo.slug, issue_ref, "job queued from a webhook");
            let reason = format!("job {} for {issue_ref}", job.id.0);
            Handled::new(
                answer(
                    StatusCode::ACCEPTED,
                    json!({ "status": "queued", "job_id": job.id.0 }),
                ),
                WebhookOutcome::Queued,
                Some(reason),
                Some(repo.id),
            )
            .with_job(job.id)
        }
        Delivered::AlreadyLive(job) => {
            tracing::info!(
                delivery,
                job = job.0,
                issue_ref,
                "the issue already has a live job"
            );
            Handled::new(
                answer(
                    StatusCode::OK,
                    json!({ "status": "already_queued", "job_id": job.0 }),
                ),
                WebhookOutcome::AlreadyLive,
                Some(format!("{issue_ref} already has job {}", job.0)),
                Some(repo.id),
            )
            .with_job(job)
        }
        Delivered::Refused(job) => refused(hooks, delivery, repo, issue_ref, job),
        Delivered::Duplicate => {
            tracing::info!(delivery, "webhook delivery received before");
            Handled::new(
                answer(StatusCode::OK, json!({ "status": "duplicate" })),
                WebhookOutcome::Duplicate,
                None,
                Some(repo.id),
            )
        }
    }
}

/// A job refused because its repo's budget is spent: its issue is told,
/// without the answer waiting for GitHub or GitLab.
fn refused(
    hooks: &Hooks,
    delivery: &str,
    repo: &Repo,
    issue_ref: &str,
    job: Box<aegis_store::Job>,
) -> Handled {
    tracing::info!(delivery, job = job.id.0, repo = %repo.slug, issue_ref, "job refused: the repo's budget is spent");
    let (job_id, reason) = (job.id.0, job.reason.clone());
    let notifier = crate::notifier::CompositeNotifier::new()
        .with("github", hooks.config.notifier.clone())
        .with("gitlab", hooks.config.gitlab_notifier.clone());
    tokio::spawn(async move { crate::worker::tell(&notifier, &job, None).await });
    let why = reason
        .clone()
        .unwrap_or_else(|| "the repo's budget is spent".into());
    Handled::new(
        answer(
            StatusCode::OK,
            json!({ "status": "refused", "job_id": job_id, "reason": reason }),
        ),
        WebhookOutcome::Refused,
        Some(why),
        Some(repo.id),
    )
    .with_job(JobId(job_id))
}

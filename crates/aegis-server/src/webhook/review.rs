//! A review round asked for on the agent's PR (#244, #826), one step after
//! the other: the job that opened the PR is found by the PR's URL, the
//! sender must be able to write to the job's repo, and the store queues
//! the round, within the PR's rounds. A refused round is told on the PR.

use std::ops::ControlFlow::{self, Break, Continue};

use super::*;

/// A step of the way: go on with its value, or stop with the answer.
type Step<T> = ControlFlow<Handled, T>;

/// The round `sender` asked for on PR `pr_url` (`issue_ref` on its forge),
/// answered.
pub(super) async fn review_round(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    issue_ref: &str,
    pr_url: &str,
    sender: &str,
) -> Handled {
    let (root, repo) = match opened_by(hooks, at, pr_url).await {
        Continue(found) => found,
        Break(handled) => return handled,
    };
    let on_app = (at.via == Some(Via::App)).then_some(repo.tenant_id);
    if let Break(handled) = sender_may_ask(hooks, at, &repo, sender, on_app).await {
        return handled;
    }
    let delivered = hooks
        .store
        .deliver_review(
            &NewDelivery {
                source: at.source,
                delivery_id: at.delivery.to_owned(),
                event: at.event.to_owned(),
            },
            root.id,
        )
        .await;
    let round = Round {
        root: &root,
        repo: &repo,
        issue_ref,
        on_app,
    };
    answered(hooks, at, round, delivered).await
}

/// The round's PR: the job that opened it, its repo, and how to tell the
/// PR when the round is refused.
#[derive(Clone, Copy)]
struct Round<'a> {
    root: &'a aegis_store::Job,
    repo: &'a Repo,
    /// The PR on its forge, as [`crate::lifecycle::parse_issue_ref`] reads
    /// it (`group/project!iid` on GitLab).
    issue_ref: &'a str,
    on_app: Option<aegis_store::TenantId>,
}

/// The job that opened PR `pr_url` and its repo, if the delivery came by
/// the repo's path (#244); what to answer otherwise.
async fn opened_by(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    pr_url: &str,
) -> Step<(aegis_store::Job, Repo)> {
    let delivery = at.delivery;
    let root = match hooks.store.job_by_pr_url(pr_url).await {
        Ok(Some(job)) => job,
        Ok(None) => return Break(ignored(delivery, "no job opened this pull request")),
        Err(e) => return Break(internal(delivery, &e)),
    };
    let repo = match hooks.store.repo(root.repo_id).await {
        Ok(Some(repo)) => repo,
        Ok(None) => return Break(ignored(delivery, "repository not registered")),
        Err(e) => return Break(internal(delivery, &e)),
    };
    match off_path(hooks, at.via, &repo).await {
        None => Continue((root, repo)),
        Some(Ok(why)) => Break(ignored_in(delivery, &why, Some(repo.id))),
        Some(Err(e)) => Break(internal(delivery, &e)),
    }
}

/// Whether `sender` may ask for a round, by writing to `repo`; what to
/// answer when not.
async fn sender_may_ask(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    repo: &Repo,
    sender: &str,
    on_app: Option<aegis_store::TenantId>,
) -> Step<()> {
    let delivery = at.delivery;
    let ignored = |why: &str| ignored_in(delivery, why, Some(repo.id));
    let allowed = match sender_can_write(hooks, at.source, repo, sender, on_app).await {
        Ok(allowed) => allowed,
        Err(why) => return Break(ignored(why)),
    };
    match allowed {
        Ok(true) => Continue(()),
        Ok(false) => {
            tracing::info!(delivery, sender, repo = %repo.slug, "review round asked by someone who cannot write");
            Break(ignored("the sender cannot write to the repository"))
        }
        Err(why) => {
            tracing::warn!(delivery, why, "checking the sender's rights");
            Break(ignored("the sender's rights could not be checked"))
        }
    }
}

/// The answer to what the store made of the round.
async fn answered(
    hooks: &Hooks,
    at: DeliveryMeta<'_>,
    round: Round<'_>,
    delivered: Result<Delivered, StoreError>,
) -> Handled {
    let Round { root, repo, .. } = round;
    let delivery = at.delivery;
    match delivered {
        Ok(Delivered::Queued(job)) => {
            tracing::info!(delivery, job = job.id.0, repo = %repo.slug, round = job.review_round, "review round queued from a webhook");
            let reason = format!("review round {} of job {}", job.review_round, root.id.0);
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
        Ok(Delivered::Duplicate) => {
            tracing::info!(delivery, "webhook delivery received before");
            Handled::new(
                answer(StatusCode::OK, json!({ "status": "duplicate" })),
                WebhookOutcome::Duplicate,
                None,
                Some(repo.id),
            )
        }
        Ok(other) => internal(
            delivery,
            &StoreError::Conflict(format!("unexpected delivery result {other:?}")),
        ),
        // A live round is not a refusal: the review is read when it runs.
        Err(StoreError::Conflict(why)) if why.contains("live review round") => Handled::new(
            answer(
                StatusCode::OK,
                json!({ "status": "already_queued", "job_id": root.id.0, "reason": why }),
            ),
            WebhookOutcome::AlreadyLive,
            Some(why),
            Some(repo.id),
        )
        .with_job(root.id),
        Err(StoreError::Conflict(why) | StoreError::BudgetSpent(why)) => {
            refused(hooks, at, round, why).await
        }
        Err(e) => internal(delivery, &e),
    }
}

/// A refused round: why is told on the PR, in its repo's language.
async fn refused(hooks: &Hooks, at: DeliveryMeta<'_>, round: Round<'_>, why: String) -> Handled {
    let Round { root, repo, .. } = round;
    tracing::info!(delivery = at.delivery, why, "review round refused");
    let locale = hooks.locales.of(root.repo_id).await;
    let text = format!(
        "{}\n{}",
        aegis_pr::REPLY_MARKER,
        (locale.strings().review_refused)(&aegis_pr::inert(&why))
    );
    tell_pull(hooks, at.source, round, &text).await;
    Handled::new(
        answer(
            StatusCode::OK,
            json!({ "status": "refused", "job_id": root.id.0, "reason": why }),
        ),
        WebhookOutcome::Refused,
        Some(why),
        Some(repo.id),
    )
    .with_job(root.id)
}

/// Posts `text` on the round's PR, with the forge's client when there is
/// one: `group/project!iid` on GitLab, `owner/repo#n` on GitHub and
/// `workspace/repo#n` on Bitbucket, `KEY/slug#n` on its Data Center,
/// `project/repo#n` on Azure DevOps.
async fn tell_pull(hooks: &Hooks, source: WebhookSource, round: Round<'_>, text: &str) {
    let issue_ref = round.issue_ref;
    let config = &hooks.config;
    match source {
        WebhookSource::Gitlab => {
            if let (Some(n), Some((project, Ok(iid)))) = (
                &config.gitlab_notifier,
                issue_ref.rsplit_once('!').map(|(p, i)| (p, i.parse())),
            ) {
                n.comment_on_merge_request(project, iid, text).await;
            }
        }
        WebhookSource::AzureDevops => {
            if let (Some(n), Ok((project, name, id))) = (
                &config.azure_devops_notifier,
                crate::lifecycle::parse_issue_ref(issue_ref),
            ) {
                n.comment_on_pull_request(&project, &name, id, text).await;
            }
        }
        WebhookSource::BitbucketDc => {
            if let (Some(n), Ok((project, name, id))) = (
                &config.bitbucket_dc_notifier,
                crate::lifecycle::parse_issue_ref(issue_ref),
            ) {
                n.comment_on_pull_request(&project, &name, id, text).await;
            }
        }
        WebhookSource::Bitbucket => {
            if let (Some(n), Ok((workspace, name, id))) = (
                &config.bitbucket_notifier,
                crate::lifecycle::parse_issue_ref(issue_ref),
            ) {
                n.comment_on_pull_request(&workspace, &name, id, text).await;
            }
        }
        WebhookSource::Github
        | WebhookSource::Jira
        | WebhookSource::Backlog
        | WebhookSource::Jsm
        | WebhookSource::Servicenow => {
            if let (Some(n), Ok((owner, name, number))) = (
                &config.notifier,
                crate::lifecycle::parse_issue_ref(issue_ref),
            ) {
                n.comment(&owner, &name, number, text, round.on_app).await;
            }
        }
    }
}

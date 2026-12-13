//! The lanes a job's attempt runs (#833). The attempt finds which lanes
//! its job could take as it goes ([`Candidates`]), picks one in a fixed
//! order ([`LaneKind::first_of`]), starts it ([`JobLane::start`]) and,
//! once the run ended, does what the lane asked for after it
//! ([`FollowUp`]). A new lane is a [`LaneKind`], its place in that order,
//! and a [`JobLane`]: the attempt itself does not change.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use aegis_ledger::Outcome;
use aegis_lifecycle::{
    FeatureDelivery, FeaturePlan, FeatureRestack, FeatureRevision, FeatureTask, ForkConfig,
    IssueInput, IssueReport, LifecycleError, Platform, ReviewRound, RunConfig, ShadowPatch,
    run_feature_delivery, run_feature_restack, run_feature_revision, run_feature_sub_job,
    run_issue, run_review, run_shadow_publish,
};
use aegis_pr::{Locale, REPLY_MARKER, TokenSource};
use aegis_provider::{Observed, Provider};
use aegis_store::{Delivered, Job, JobId, Store};
use tokio_util::sync::CancellationToken;

use super::RunLedger;
use crate::metrics::JobObserver;

/// The platform a job's lane runs on: its mode's provider, observed for
/// the metrics, and the job's ledger.
pub(crate) type JobPlatform = Arc<Platform<Observed<Provider, JobObserver>, RunLedger>>;

/// A lane's run, spawned by the attempt.
pub(crate) type LaneRun = Pin<Box<dyn Future<Output = Result<IssueReport, LifecycleError>> + Send>>;

/// The lanes a job can take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaneKind {
    /// The stacked PRs above a changed part move (#702).
    Restack,
    /// A shadow job's PR, from what it kept (#699).
    Shadow,
    /// An approved feature's one PR, every part merged (#678).
    Delivery,
    /// A part of an approved feature (#678).
    SubJob,
    /// A feature's plan, sent back for revision (#677).
    Revision,
    /// A review round on the agent's PR (#243).
    Review,
    /// The issue itself: a fix, a triage, a diagnosis, a CVE or an
    /// upgrade, as the lifecycle decides.
    Issue,
}

/// Which lanes a job could take.
#[derive(Debug, Clone, Copy, Default)]
struct Found {
    restack: bool,
    shadow: bool,
    delivery: bool,
    sub_job: bool,
    revision: bool,
    review: bool,
}

impl LaneKind {
    /// The lane of a job that could take those in `found`: the first of
    /// them in this order, the issue's own when none.
    fn first_of(found: Found) -> Self {
        [
            (found.restack, Self::Restack),
            (found.shadow, Self::Shadow),
            (found.delivery, Self::Delivery),
            (found.sub_job, Self::SubJob),
            (found.revision, Self::Revision),
            (found.review, Self::Review),
        ]
        .into_iter()
        .find_map(|(found, kind)| found.then_some(kind))
        .unwrap_or(Self::Issue)
    }
}

/// The lanes a job could take, found as its attempt goes: those waiting
/// on an approval or a person before the attempt checks how the job last
/// ended, the others once its clone is up to date.
#[derive(Debug, Default)]
pub(crate) struct Candidates {
    pub(crate) revision: Option<FeatureRevision>,
    pub(crate) delivery: Option<FeatureDelivery>,
    pub(crate) shadow: Option<ShadowPatch>,
    pub(crate) restack: Option<FeatureRestack>,
    pub(crate) round: Option<(Job, ReviewRound)>,
    pub(crate) task: Option<FeatureTask>,
}

impl Candidates {
    /// A job whose plan awaits approval goes on only to revise it (#677)
    /// or to deliver the feature (#678).
    pub(crate) fn goes_on_after_approval(&self) -> bool {
        self.revision.is_some() || self.delivery.is_some()
    }

    /// A review round's root job: its issue is the one the round reads.
    pub(crate) fn review_root(&self) -> Option<&Job> {
        self.round.as_ref().map(|(root, _)| root)
    }

    pub(crate) fn kind(&self) -> LaneKind {
        LaneKind::first_of(Found {
            restack: self.restack.is_some(),
            shadow: self.shadow.is_some(),
            delivery: self.delivery.is_some(),
            sub_job: self.task.is_some(),
            revision: self.revision.is_some(),
            review: self.round.is_some(),
        })
    }

    /// The lane [`Self::kind`] picks.
    pub(crate) fn into_lane(self) -> Box<dyn JobLane> {
        let kind = self.kind();
        let Self {
            revision,
            delivery,
            shadow,
            restack,
            round,
            task,
        } = self;
        let lane: Option<Box<dyn JobLane>> = match kind {
            LaneKind::Restack => restack.map(|r| Box::new(RestackLane(r)) as Box<dyn JobLane>),
            LaneKind::Shadow => shadow.map(|s| Box::new(ShadowLane(s)) as Box<dyn JobLane>),
            LaneKind::Delivery => delivery.map(|d| Box::new(DeliveryLane(d)) as Box<dyn JobLane>),
            LaneKind::SubJob => task.map(|t| Box::new(SubJobLane(t)) as Box<dyn JobLane>),
            LaneKind::Revision => revision.map(|r| Box::new(RevisionLane(r)) as Box<dyn JobLane>),
            LaneKind::Review => {
                round.map(|(root, round)| Box::new(ReviewLane { root, round }) as Box<dyn JobLane>)
            }
            LaneKind::Issue => Some(Box::new(IssueLane)),
        };
        lane.expect("`kind` picks a lane that was found")
    }
}

/// One lane of the lifecycle: what it runs on the job's issue, and what
/// the server does once that run ended.
pub(crate) trait JobLane: Send {
    fn kind(&self) -> LaneKind;

    /// The lane's run on `issue`, for the attempt to spawn, and what to do
    /// after it.
    fn start(
        self: Box<Self>,
        platform: JobPlatform,
        issue: IssueInput,
        cancel: CancellationToken,
    ) -> (LaneRun, FollowUp);
}

struct IssueLane;

impl JobLane for IssueLane {
    fn kind(&self) -> LaneKind {
        LaneKind::Issue
    }

    fn start(
        self: Box<Self>,
        platform: JobPlatform,
        issue: IssueInput,
        cancel: CancellationToken,
    ) -> (LaneRun, FollowUp) {
        (
            Box::pin(run_issue(platform, issue, cancel)),
            FollowUp::default(),
        )
    }
}

/// A lane that runs the lifecycle's `$run` on what it found, and asks for
/// nothing after it but what every lane gets.
macro_rules! payload_lane {
    ($lane:ident($payload:ty), $kind:ident, $run:path) => {
        struct $lane($payload);

        impl JobLane for $lane {
            fn kind(&self) -> LaneKind {
                LaneKind::$kind
            }

            fn start(
                self: Box<Self>,
                platform: JobPlatform,
                issue: IssueInput,
                cancel: CancellationToken,
            ) -> (LaneRun, FollowUp) {
                (
                    Box::pin($run(platform, issue, self.0, cancel)),
                    FollowUp::default(),
                )
            }
        }
    };
}

payload_lane!(RestackLane(FeatureRestack), Restack, run_feature_restack);
payload_lane!(ShadowLane(ShadowPatch), Shadow, run_shadow_publish);
payload_lane!(
    DeliveryLane(FeatureDelivery),
    Delivery,
    run_feature_delivery
);
payload_lane!(SubJobLane(FeatureTask), SubJob, run_feature_sub_job);
payload_lane!(
    RevisionLane(FeatureRevision),
    Revision,
    run_feature_revision
);

struct ReviewLane {
    root: Job,
    round: ReviewRound,
}

impl JobLane for ReviewLane {
    fn kind(&self) -> LaneKind {
        LaneKind::Review
    }

    fn start(
        self: Box<Self>,
        platform: JobPlatform,
        issue: IssueInput,
        cancel: CancellationToken,
    ) -> (LaneRun, FollowUp) {
        let Self { root, round } = *self;
        let follow_up = FollowUp {
            reply_on: Some(round.pull.number),
            restack_above: Some(root),
        };
        (
            Box::pin(run_review(platform, issue, round, cancel)),
            follow_up,
        )
    }
}

/// Where a job's PRs go, kept from its configuration before the platform
/// takes it: what [`FollowUp::after`] needs.
pub(crate) struct Publishing {
    fork: ForkConfig,
    token: TokenSource,
    locale: Locale,
    /// The repo's ceiling on what a feature may spend (#675).
    epic_budget_usd: Option<f64>,
}

impl Publishing {
    pub(crate) fn of(config: &RunConfig, token: &TokenSource) -> Self {
        Self {
            fork: config.repo.fork.clone(),
            token: token.clone(),
            locale: config.repo.locale,
            epic_budget_usd: config.repo.feature_lane.epic_budget_usd,
        }
    }
}

/// What the server does once a lane's run ended, beyond recording it.
#[derive(Debug, Default)]
pub(crate) struct FollowUp {
    /// A review round's PR: told why when the round pushed nothing.
    reply_on: Option<u64>,
    /// A review round's root job: the stacked parts above it follow a
    /// round that pushed (#702).
    restack_above: Option<Job>,
}

impl FollowUp {
    /// The lane's follow-up of `report`, then every lane's: a feature's
    /// plan kept for its approval (#677). Each step is logged when it
    /// fails; the job's end stands.
    pub(crate) async fn after(
        self,
        store: &Store,
        job: &Job,
        report: &IssueReport,
        publishing: &Publishing,
    ) {
        let pushed = report.outcome == Outcome::PrOpened;
        if let Some(number) = self.reply_on.filter(|_| !pushed) {
            let text = pushed_nothing(publishing.locale, report.reason.as_deref(), job.id);
            reply_on_pull(publishing, number, &text).await;
        }
        if let Some(plan) = &report.plan {
            keep_plan(store, job, plan, publishing.epic_budget_usd).await;
        }
        if let Some(root) = self.restack_above.filter(|_| pushed) {
            queue_restack(store, &root).await;
        }
    }
}

/// The reply on a PR a review round pushed nothing to: why, for its
/// reviewers.
fn pushed_nothing(locale: Locale, reason: Option<&str>, job: JobId) -> String {
    let reason = reason.unwrap_or("it stopped");
    format!(
        "{REPLY_MARKER}\n{}\n\n<sub>aegis-code job {}</sub>",
        (locale.strings().pushed_nothing)(&aegis_pr::inert(reason)),
        job.0
    )
}

async fn reply_on_pull(publishing: &Publishing, number: u64, text: &str) {
    match aegis_lifecycle::fork_forge_of(&publishing.fork, &publishing.token) {
        Ok(forge) => {
            if let Err(e) = forge.comment_on_request(number, text).await {
                tracing::warn!(error = %e, "replying on the PR");
            }
        }
        Err(e) => tracing::warn!(error = %e, "replying on the PR"),
    }
}

/// A round pushed to a stacked part: the parts above it follow (#702).
async fn queue_restack(store: &Store, root: &Job) {
    let actor = aegis_store::Actor::system();
    match crate::feature_restack::queue_above(store, root, None, &actor).await {
        Ok(Some(Delivered::Queued(restack))) => {
            tracing::info!(job = root.id.0, restack = restack.id.0, "restack queued");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(job = root.id.0, error = ?e, "queueing a restack"),
    }
}

/// Keeps a feature's plan (#677) for its approval, with the repo's
/// ceiling on what the feature may spend (#675). The RFC is posted with
/// the job's end either way; a plan the store could not keep is logged,
/// and its approval finds none.
async fn keep_plan(store: &Store, job: &Job, plan: &FeaturePlan, budget: Option<f64>) {
    let kept = match serde_json::to_value(plan) {
        Ok(value) => store.save_feature_plan(job.id, &value).await,
        Err(e) => {
            tracing::error!(job = job.id.0, error = %e, "the feature's plan is not JSON");
            return;
        }
    };
    match kept {
        Ok(kept) => tracing::info!(
            job = job.id.0,
            revision = kept.revision,
            "feature plan kept"
        ),
        Err(e) => {
            tracing::error!(job = job.id.0, error = %e, "keeping the feature's plan");
            return;
        }
    }
    if budget.is_some() {
        let actor = aegis_store::Actor::system();
        if let Err(e) = store.set_epic_budget_by(job.id, budget, &actor).await {
            tracing::warn!(job = job.id.0, error = %e, "setting the feature's budget");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_with_no_other_lane_runs_its_issue() {
        assert_eq!(LaneKind::first_of(Found::default()), LaneKind::Issue);
        assert_eq!(Candidates::default().kind(), LaneKind::Issue);
        assert_eq!(Candidates::default().into_lane().kind(), LaneKind::Issue);
    }

    #[test]
    fn each_lane_runs_when_it_is_the_only_one_found() {
        let only = |set: fn(&mut Found)| {
            let mut found = Found::default();
            set(&mut found);
            LaneKind::first_of(found)
        };
        assert_eq!(only(|f| f.restack = true), LaneKind::Restack);
        assert_eq!(only(|f| f.shadow = true), LaneKind::Shadow);
        assert_eq!(only(|f| f.delivery = true), LaneKind::Delivery);
        assert_eq!(only(|f| f.sub_job = true), LaneKind::SubJob);
        assert_eq!(only(|f| f.revision = true), LaneKind::Revision);
        assert_eq!(only(|f| f.review = true), LaneKind::Review);
    }

    #[test]
    fn the_lanes_found_together_go_by_their_order() {
        let all = Found {
            restack: true,
            shadow: true,
            delivery: true,
            sub_job: true,
            revision: true,
            review: true,
        };
        assert_eq!(LaneKind::first_of(all), LaneKind::Restack);
        let found = Found {
            restack: false,
            ..all
        };
        assert_eq!(LaneKind::first_of(found), LaneKind::Shadow);
        let found = Found {
            shadow: false,
            ..found
        };
        assert_eq!(LaneKind::first_of(found), LaneKind::Delivery);
        let found = Found {
            delivery: false,
            ..found
        };
        assert_eq!(LaneKind::first_of(found), LaneKind::SubJob);
        let found = Found {
            sub_job: false,
            ..found
        };
        assert_eq!(LaneKind::first_of(found), LaneKind::Revision);
        let found = Found {
            revision: false,
            ..found
        };
        assert_eq!(LaneKind::first_of(found), LaneKind::Review);
    }

    #[test]
    fn a_shadow_patch_found_runs_the_shadow_lane() {
        let shadow = ShadowPatch {
            kept: aegis_ledger::ShadowKept {
                answer: "{}".into(),
                base: "abc".into(),
            },
            diff: String::new(),
        };
        let candidates = Candidates {
            shadow: Some(shadow),
            ..Candidates::default()
        };
        assert!(!candidates.goes_on_after_approval());
        assert!(candidates.review_root().is_none());
        assert_eq!(candidates.into_lane().kind(), LaneKind::Shadow);
    }

    #[test]
    fn a_round_that_pushed_nothing_tells_why_with_its_job() {
        let text = pushed_nothing(Locale::default(), Some("budget spent"), JobId(42));
        assert!(text.starts_with(REPLY_MARKER), "{text}");
        assert!(text.contains("budget spent"), "{text}");
        assert!(text.contains("aegis-code job 42"), "{text}");
        let text = pushed_nothing(Locale::default(), None, JobId(42));
        assert!(text.contains("it stopped"), "{text}");
    }
}

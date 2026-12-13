//! Every [`JobNotifier`] a worker tells of a job's end, one after the
//! other (#825): the forges' (GitHub, GitLab), the trackers', ChatOps'.
//! Each runs in its own task, so one that panics or hangs neither stops
//! the others nor the worker's slot: a panic is logged, and a notifier
//! still running at [`TIME_LIMIT`] is stopped and logged.
//!
//! Bitbucket Cloud, Bitbucket Data Center and Azure DevOps make no jobs of
//! their issues: their review rounds tell their PRs themselves (the review
//! lane), and their notifiers answer the webhooks. None is told of a job's
//! end here.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use aegis_store::Job;
use tokio::task::JoinHandle;

use crate::worker::JobNotifier;

/// How long one notifier may take to tell of a job's end. Each should
/// bound its own time (a few HTTP calls); this only keeps one that does
/// not from holding the job's slot.
pub const TIME_LIMIT: Duration = Duration::from_secs(120);

/// [`JobNotifier`] behind a pointer: its future boxed, so notifiers of
/// different types share one list.
trait DynNotifier: Send + Sync + 'static {
    fn job_ended_boxed<'a>(
        &'a self,
        job: &'a Job,
        diagnosis: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

impl<N: JobNotifier> DynNotifier for N {
    fn job_ended_boxed<'a>(
        &'a self,
        job: &'a Job,
        diagnosis: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(self.job_ended(job, diagnosis))
    }
}

/// One notifier of the list, with the name its failures are logged under.
struct Named {
    name: &'static str,
    notifier: Arc<dyn DynNotifier>,
}

/// Tells each of its notifiers of a job's end, in the order they were
/// added, each on its own (see the module's doc).
pub struct CompositeNotifier {
    notifiers: Vec<Named>,
    time_limit: Duration,
}

impl std::fmt::Debug for CompositeNotifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompositeNotifier")
            .field("notifiers", &self.names())
            .field("time_limit", &self.time_limit)
            .finish()
    }
}

impl Default for CompositeNotifier {
    fn default() -> Self {
        Self::new()
    }
}

impl CompositeNotifier {
    /// No notifier yet: tells no one.
    pub fn new() -> Self {
        Self {
            notifiers: Vec::new(),
            time_limit: TIME_LIMIT,
        }
    }

    /// The same, telling `notifier` too, after the others; its failures
    /// are logged as `name`'s.
    pub fn with<N: JobNotifier>(self, name: &'static str, notifier: N) -> Self {
        let mut notifiers = self.notifiers;
        notifiers.push(Named {
            name,
            notifier: Arc::new(notifier),
        });
        Self { notifiers, ..self }
    }

    /// The same, giving each notifier `limit` instead of [`TIME_LIMIT`].
    pub fn with_time_limit(self, limit: Duration) -> Self {
        Self {
            time_limit: limit,
            ..self
        }
    }

    /// The notifiers' names, in the order they are told.
    pub fn names(&self) -> Vec<&'static str> {
        self.notifiers.iter().map(|n| n.name).collect()
    }

    /// Tells `named`, in its own task, of `job`'s end.
    async fn tell_one(&self, named: &Named, job: &Job, diagnosis: Option<&str>) {
        let notifier = Arc::clone(&named.notifier);
        let (job_id, job, diagnosis) = (job.id.0, job.clone(), diagnosis.map(str::to_owned));
        let mut task = AbortOnDrop(tokio::spawn(async move {
            notifier.job_ended_boxed(&job, diagnosis.as_deref()).await;
        }));
        match tokio::time::timeout(self.time_limit, &mut task.0).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::error!(
                notifier = named.name,
                job = job_id,
                error = %e,
                "the notifier failed telling of the job's end"
            ),
            Err(_) => tracing::warn!(
                notifier = named.name,
                job = job_id,
                limit_s = self.time_limit.as_secs(),
                "the notifier ran out of time telling of the job's end"
            ),
        }
    }
}

impl JobNotifier for CompositeNotifier {
    async fn job_ended(&self, job: &Job, diagnosis: Option<&str>) {
        for named in &self.notifiers {
            self.tell_one(named, job, diagnosis).await;
        }
    }
}

/// A task stopped when its handle is dropped: one past its time, or one
/// whose worker is shutting down.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use aegis_ledger::IssueId;
    use aegis_store::{JobId, JobSource, JobStatus, RepoId};
    use time::OffsetDateTime;

    use super::*;

    fn job() -> Job {
        let now = OffsetDateTime::now_utc();
        Job {
            id: JobId(7),
            repo_id: RepoId(1),
            issue_ref: "typst/typst#12".into(),
            ledger_key: IssueId::parse("typst-12").unwrap(),
            source: JobSource::Github,
            priority: None,
            sla_deadline: None,
            status: JobStatus::Done,
            outcome: None,
            attempts: 1,
            locked_by: None,
            locked_until: None,
            created_at: now,
            updated_at: now,
            run_after: now,
            retries: 0,
            cancel_requested: false,
            reason: None,
            pr_url: None,
            retry_of: None,
            review_of: None,
            review_round: 0,
            shadow: false,
            publish_of: None,
        }
    }

    /// What the test notifiers were told, in order.
    type Told = Arc<Mutex<Vec<String>>>;

    /// Notes each job's end it is told of, with the diagnosis.
    struct Recording(&'static str, Told);

    impl JobNotifier for Recording {
        async fn job_ended(&self, job: &Job, diagnosis: Option<&str>) {
            let line = format!("{} {} {}", self.0, job.id.0, diagnosis.unwrap_or("-"));
            self.1.lock().unwrap().push(line);
        }
    }

    struct Panicking;

    impl JobNotifier for Panicking {
        async fn job_ended(&self, _job: &Job, _diagnosis: Option<&str>) {
            panic!("the notifier broke");
        }
    }

    struct Hanging;

    impl JobNotifier for Hanging {
        async fn job_ended(&self, _job: &Job, _diagnosis: Option<&str>) {
            std::future::pending::<()>().await;
        }
    }

    #[tokio::test]
    async fn each_notifier_is_told_in_the_order_it_was_added() {
        let told = Told::default();
        let notifier = CompositeNotifier::new()
            .with("github", Recording("github", told.clone()))
            .with("tracker", Recording("tracker", told.clone()))
            .with("chatops", Recording("chatops", told.clone()));
        assert_eq!(notifier.names(), ["github", "tracker", "chatops"]);

        notifier.job_ended(&job(), Some("report")).await;
        assert_eq!(
            *told.lock().unwrap(),
            ["github 7 report", "tracker 7 report", "chatops 7 report"]
        );
    }

    #[tokio::test]
    async fn a_notifier_that_panics_does_not_stop_the_others() {
        let told = Told::default();
        let notifier = CompositeNotifier::new()
            .with("first", Recording("first", told.clone()))
            .with("broken", Panicking)
            .with("last", Recording("last", told.clone()));

        notifier.job_ended(&job(), None).await;
        assert_eq!(*told.lock().unwrap(), ["first 7 -", "last 7 -"]);
    }

    #[tokio::test]
    async fn a_notifier_out_of_time_is_stopped_and_the_others_told() {
        let told = Told::default();
        let notifier = CompositeNotifier::new()
            .with("hung", Hanging)
            .with("last", Recording("last", told.clone()))
            .with_time_limit(Duration::from_millis(50));

        let job = job();
        let ended = tokio::time::timeout(Duration::from_secs(5), notifier.job_ended(&job, None));
        ended.await.expect("the hung notifier is given up on");
        assert_eq!(*told.lock().unwrap(), ["last 7 -"]);
    }

    #[tokio::test]
    async fn with_no_notifier_no_one_is_told() {
        let notifier = CompositeNotifier::default();
        assert!(notifier.names().is_empty());
        notifier.job_ended(&job(), None).await;
    }

    #[tokio::test]
    async fn a_missing_optional_notifier_is_skipped() {
        let told = Told::default();
        let notifier = CompositeNotifier::new()
            .with("chatops", None::<Recording>)
            .with("tracker", Recording("tracker", told.clone()));

        notifier.job_ended(&job(), None).await;
        assert_eq!(*told.lock().unwrap(), ["tracker 7 -"]);
    }
}

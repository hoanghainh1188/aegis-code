//! Error spikes, found before any ticket (#706). A repo whose settings have
//! `apm` (Sentry or Datadog, #452) and `apm_anomaly` (the schedule and the
//! thresholds) is checked every `apm_anomaly.every_s`: its APM source's
//! errors of the last `window_minutes`, counted per error type, against the
//! same window `baseline_days` earlier. A type that is new, or grew past
//! `ratio` times its baseline, is a spike; right after a release the
//! thresholds are halved (`aegis_tracker::anomalies`).
//!
//! Each spike becomes an `apm` job, written with the spike in one
//! transaction (`Store::deliver_anomaly`): a fingerprint diagnosed within
//! `dedupe_days` is not diagnosed again, and a repo gets at most
//! `max_jobs_per_day`. The job diagnoses the spike in the diagnosis lane
//! (ADR 0012) whatever the repo's `triage_lane`, and never opens a PR; its
//! report is kept with the job for its page.
//!
//! Each repo's schedule is a row of the database (`apm:<repo id>`); the
//! `api` role checks every `apm.check_s` which are due, one process per
//! period (ADR 0003 §4).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aegis_ledger::{IssueId, IssueKind};
use aegis_lifecycle::IssueInput;
use aegis_secrets::Secrets;
use aegis_store::{
    ANOMALY_FIX_SUFFIX, AnomalyLimits, AnomalySkipped, Delivered, Job, JobSource, NewAnomaly,
    NewJob, Page, Repo, Store, StoreError,
};
use aegis_tracker::anomalies;
pub use aegis_tracker::{AnomalyConfig, ReportTo};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;

use crate::runner::Attempt;
use crate::tracker::{Unusable, apm_client};

/// Repos read per page while checking.
const REPO_PAGE: u32 = 100;
/// Characters of the repo's slug in a spike's ledger key.
const SLUG_IN_KEY: usize = 16;

/// Where `repo`'s spike reports go: the dashboard when its settings say
/// nothing, and, with a warning, when `apm_anomaly.report_to` does not
/// read (#878): nothing is posted on the repo that it did not ask for.
pub fn report_to(repo: &Repo) -> ReportTo {
    let to = crate::repo_settings::part::<ReportTo>(repo, &["apm_anomaly", "report_to"]);
    crate::repo_settings::or_warn(
        to.map(Option::unwrap_or_default),
        ReportTo::Dashboard,
        "the spike's report stays on the dashboard",
    )
}

/// What [`Store::deliver_anomaly`] holds a repo's spikes to.
fn limits(config: &AnomalyConfig) -> AnomalyLimits {
    AnomalyLimits {
        dedupe: config.dedupe(),
        per_day: config.max_jobs_per_day,
    }
}

/// `repo`'s spike settings, `None` when it is not checked.
pub fn anomaly_config(repo: &Repo) -> Result<Option<AnomalyConfig>, Unusable> {
    let bad = |e: String| Unusable::Config(format!("repo `{}`: {e}", repo.slug));
    let config: AnomalyConfig = match repo.config.get("apm_anomaly") {
        None | Some(serde_json::Value::Null) => return Ok(None),
        Some(value) => {
            serde_json::from_value(value.clone()).map_err(|e| bad(format!("apm_anomaly: {e}")))?
        }
    };
    config.check().map_err(bad)?;
    if repo
        .config
        .get("apm")
        .is_none_or(serde_json::Value::is_null)
    {
        return Err(bad("apm_anomaly needs `apm`".into()));
    }
    Ok(Some(config))
}

fn schedule(repo: &Repo) -> String {
    format!("apm:{}", repo.id.0)
}

fn millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// The `n`th spike of a check: its `issue_ref` and ledger key.
fn new_spike(repo: &Repo, ms: u128, n: usize) -> Option<(String, IssueId)> {
    let slug: String = repo
        .slug
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(SLUG_IN_KEY)
        .collect();
    let name = format!("apm-{ms}-{n}");
    let key = format!("{}-{}-{name}", slug.trim_matches('-'), repo.id.0);
    Some((name, IssueId::parse(key).ok()?))
}

fn minutes(n: u32) -> String {
    if n.is_multiple_of(60) {
        match n / 60 {
            1 => "the last hour".to_owned(),
            h => format!("the last {h} hours"),
        }
    } else {
        format!("the last {n} minutes")
    }
}

/// One check of `repo` at `now`: its spikes queued as `apm` jobs. The jobs
/// refused for the repo's budget are returned; a repo whose APM fails is
/// logged and skipped.
pub async fn check_repo_at(
    store: &Store,
    secrets: &Secrets,
    repo: &Repo,
    now: OffsetDateTime,
) -> Result<Vec<Job>, StoreError> {
    let config = match anomaly_config(repo) {
        Ok(Some(config)) => config,
        Ok(None) => return Ok(Vec::new()),
        Err(e) => {
            tracing::warn!(repo = %repo.slug, error = %e, "APM spikes not checked");
            return Ok(Vec::new());
        }
    };
    let client = match apm_client(repo, secrets).await {
        Ok(Some(client)) if client.counts_errors() => client,
        Ok(_) => {
            tracing::warn!(repo = %repo.slug, "APM spikes not checked: its APM source counts no errors per type");
            return Ok(Vec::new());
        }
        Err(e) => {
            tracing::warn!(repo = %repo.slug, error = %e, "APM spikes not checked");
            return Ok(Vec::new());
        }
    };
    let window = time::Duration::minutes(i64::from(config.window_minutes));
    let back = time::Duration::days(i64::from(config.baseline_days));
    let start = now - window;
    let counted = async {
        let current = client.error_counts(start, now).await?;
        let baseline = client.error_counts(start - back, now - back).await?;
        Ok::<_, aegis_tracker::TrackerError>((current, baseline))
    };
    let (current, baseline) = match counted.await {
        Ok(counts) => counts,
        Err(e) => {
            tracing::warn!(repo = %repo.slug, error = %e, "counting APM errors");
            return Ok(Vec::new());
        }
    };
    let release = client.latest_release().await.unwrap_or_else(|e| {
        tracing::warn!(repo = %repo.slug, error = %e, "reading the newest APM release");
        None
    });
    let spikes = anomalies(
        &current,
        &baseline,
        release.as_ref(),
        start,
        &config.rules(),
    );
    let mut refused = Vec::new();
    let ms = millis();
    let window_text = minutes(config.window_minutes);
    for (n, spike) in spikes.iter().enumerate() {
        let Some((name, ledger_key)) = new_spike(repo, ms, n) else {
            continue;
        };
        let job = NewJob {
            repo_id: repo.id,
            issue_ref: name.clone(),
            ledger_key,
            source: JobSource::Apm,
            priority: None,
            sla_deadline: None,
        };
        let anomaly = NewAnomaly {
            fingerprint: spike.fingerprint.chars().take(300).collect(),
            title: spike.headline(),
            body: spike.to_markdown(client.provider(), &window_text),
        };
        match store
            .deliver_anomaly(&job, &anomaly, limits(&config))
            .await?
        {
            Ok(Delivered::Queued(job)) => {
                tracing::info!(job = job.id.0, repo = %repo.slug, fingerprint = %spike.fingerprint, count = spike.count, baseline = spike.baseline, "APM error spike queued for diagnosis");
            }
            Ok(Delivered::Refused(job)) => refused.push(*job),
            Ok(Delivered::Duplicate | Delivered::AlreadyLive(_))
            | Err(AnomalySkipped::Seen | AnomalySkipped::Live) => {}
            Err(AnomalySkipped::Capped) => {
                tracing::info!(repo = %repo.slug, "APM error spikes capped for the day");
                break;
            }
        }
    }
    Ok(refused)
}

/// Checks every repo whose schedule is due and this process claims. The
/// jobs refused for a repo's budget are returned.
pub async fn check_due(store: &Store, secrets: &Secrets) -> Result<Vec<Job>, StoreError> {
    let mut refused = Vec::new();
    let mut page = Page::first(REPO_PAGE);
    loop {
        let repos = store.list_repos(page).await?;
        for repo in &repos.items {
            let every = match anomaly_config(repo) {
                Ok(Some(config)) => config.every(),
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(repo = %repo.slug, error = %e, "APM spikes not checked");
                    continue;
                }
            };
            if store.claim_poll(&schedule(repo), every).await? {
                refused
                    .extend(check_repo_at(store, secrets, repo, OffsetDateTime::now_utc()).await?);
            }
        }
        match repos.next_page() {
            Some(next) => page = next,
            None => return Ok(refused),
        }
    }
}

/// Checks the schedules every `check` until `shutdown`. Database errors
/// are logged and tried again.
pub async fn run_checker(
    store: Store,
    secrets: Secrets,
    check: Duration,
    shutdown: CancellationToken,
) {
    tracing::info!(check = ?check, "APM spike checker started");
    loop {
        match check_due(&store, &secrets).await {
            Ok(refused) => {
                for job in refused {
                    tracing::warn!(job = job.id.0, reason = ?job.reason, "APM spike not diagnosed");
                }
            }
            Err(e) => tracing::error!(error = %e, "checking APM spikes"),
        }
        tokio::select! {
            () = shutdown.cancelled() => break,
            () = tokio::time::sleep(check) => {}
        }
    }
    tracing::info!("APM spike checker stopped");
}

/// The issue of an `apm` job of `repo`, under its ledger key: the spike
/// as it was found, of kind Anomaly, for the diagnosis lane. A spike's fix
/// job (`issue_ref` ending `-fix`, asked for by a person, 3/3) is the
/// spike with its diagnosis, of kind Bug, for the fix loop: its PR links
/// the ticket the report was posted to, if it was.
pub async fn apm_issue(job: &Job, repo: &Repo, store: &Store) -> Result<IssueInput, Attempt> {
    let fix = job.issue_ref.strip_suffix(ANOMALY_FIX_SUFFIX);
    let spike = fix.unwrap_or(&job.issue_ref);
    let infra = |e: StoreError| Attempt::Infra(e.to_string());
    let (title, body) = store
        .anomaly(repo.id, spike)
        .await
        .map_err(infra)?
        .ok_or_else(|| {
            Attempt::Rejected(format!("repo `{}` has no APM spike `{spike}`", repo.slug))
        })?;
    let issue = IssueInput {
        cve: None,
        upgrade: None,
        id: job.ledger_key.as_str().to_owned(),
        title,
        body,
        url: String::new(),
        base: None,
        hidden: None,
        kind: Some(IssueKind::Anomaly),
        source: Some("apm".into()),
        memory: String::new(),
    };
    if fix.is_none() {
        return Ok(issue);
    }
    let report = store.anomaly_report(repo.id, spike).await.map_err(infra)?;
    let url = match store.anomaly_ticket(repo.id, spike).await.map_err(infra)? {
        Some(ticket) => ticket_url(repo, &ticket).unwrap_or_default(),
        None => String::new(),
    };
    let mut body = issue.body;
    if let Some(report) = report {
        body.push_str(
            "\n\nIts diagnosis, before the fix was asked for (read-only, checked \
                       sources):\n\n",
        );
        body.push_str(&report);
    }
    Ok(IssueInput {
        title: format!("Fix: {}", issue.title),
        body,
        url,
        // A person asked for a fix: the code is worked on, not triaged.
        kind: Some(IssueKind::Bug),
        ..issue
    })
}

/// The web address of `owner/name#12` on the repo's GitHub.
fn ticket_url(repo: &Repo, ticket: &str) -> Option<String> {
    let (path, number) = ticket.rsplit_once('#')?;
    let host = repo
        .url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())?;
    Some(format!("https://{host}/{path}/issues/{number}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_reads_as_words() {
        assert_eq!(minutes(60), "the last hour");
        assert_eq!(minutes(180), "the last 3 hours");
        assert_eq!(minutes(45), "the last 45 minutes");
    }
}

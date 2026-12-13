//! The runner of real jobs: the issue's lifecycle (#16) in its own
//! worktree and gate containers, with the job's ledger in PostgreSQL. Each
//! job runs with its repo's configuration from the `repos` table: the
//! mode's provider and models, the repo's own image, Sonar project,
//! allow-list and budget (#24, #162). Its secrets (the mode's API key,
//! the fork's and Sonar's tokens) come from the server's store (#30), as
//! they are when the attempt starts.
//!
//! Every attempt of a job writes to the same ledger (`jobs.ledger_key`),
//! so the router's budget counts what earlier attempts spent: the cap is
//! the job's, not the attempt's (ADR 0003 §3). Each event also records the
//! run that wrote it, so the cost of an interrupted attempt is measurable.
//!
//! A `jira` or `backlog` job reads its ticket from its repo's tracker
//! (#26); a `sonar` job the warnings its batch took, read again from the
//! repo's Sonar (#27); a `github` or `cli` job its GitHub issue.
//!
//! The attempt adds its repo's slug and language to the worker's `job`
//! span, which the issue's task runs in, and its model calls are counted
//! under them ([`JobObserver`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use aegis_lang::Profiles;
use aegis_ledger::{
    IssueId, IssueRecord, LedgerError, LedgerEvent, LedgerStore, Outcome, PriceTable,
};
use aegis_lifecycle::{
    CveTarget, ForkPlatform, IssueInput, LifecycleError, ModeConfig, Modes, Platform, RepoRun,
    ReviewRound,
};
use aegis_pr::{PrError, TokenSource, TokenUse};
use aegis_provider::{Observed, Provider};
use aegis_secrets::{Secret, Secrets};
use aegis_store::{Claim, Job, JobId, JobSource, ModeName, PgLedger, RepoId, RunId, Store};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

mod finding;
mod issues;
mod lane;

use crate::anomaly::apm_issue;
use crate::metrics::JobObserver;
use crate::runner::{Attempt, JobRunner};
use crate::sonar::sonar_issue;
use crate::tracker::{enrich_with_apm, ticket_issue};
pub(crate) use issues::parse_issue_ref;
use lane::{Candidates, JobPlatform, LaneRun, Publishing};

/// The Postgres ledger, with each event tied to the run of its job that is
/// writing it at the moment.
#[derive(Debug, Clone)]
pub struct RunLedger {
    pg: PgLedger,
    runs: Arc<Mutex<HashMap<IssueId, RunId>>>,
}

impl RunLedger {
    pub fn new(pg: PgLedger) -> Self {
        Self {
            pg,
            runs: Arc::default(),
        }
    }

    fn runs(&self) -> std::sync::MutexGuard<'_, HashMap<IssueId, RunId>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tags the ledger's events with `run` until the guard is dropped.
    fn tag(&self, issue: IssueId, run: RunId) -> RunTag {
        self.runs().insert(issue.clone(), run);
        RunTag {
            ledger: self.clone(),
            issue,
        }
    }
}

struct RunTag {
    ledger: RunLedger,
    issue: IssueId,
}

impl Drop for RunTag {
    fn drop(&mut self) {
        self.ledger.runs().remove(&self.issue);
    }
}

impl LedgerStore for RunLedger {
    async fn append(&self, issue: &IssueId, event: &LedgerEvent) -> Result<(), LedgerError> {
        let run = self.runs().get(issue).copied();
        self.pg.append_in_run(issue, event, run).await?;
        match event {
            LedgerEvent::Triaged { triage } => crate::metrics::metrics().triaged(triage.category),
            LedgerEvent::SecretsBlocked { place, count } => {
                crate::metrics::metrics().secrets_blocked(place, *count);
            }
            LedgerEvent::Diagnosed { category, .. } => {
                crate::metrics::metrics().diagnosed(*category);
            }
            _ => {}
        }
        Ok(())
    }

    async fn events(&self, issue: &IssueId) -> Result<Vec<LedgerEvent>, LedgerError> {
        self.pg.events(issue).await
    }

    async fn save_record(&self, record: &IssueRecord) -> Result<(), LedgerError> {
        self.pg.save_record(record).await
    }

    async fn issues(&self) -> Result<Vec<IssueId>, LedgerError> {
        self.pg.issues().await
    }

    async fn save_checkpoint(
        &self,
        issue: &IssueId,
        checkpoint: &aegis_ledger::Checkpoint,
    ) -> Result<(), LedgerError> {
        self.pg.save_checkpoint(issue, checkpoint).await
    }

    async fn checkpoint(
        &self,
        issue: &IssueId,
    ) -> Result<Option<aegis_ledger::Checkpoint>, LedgerError> {
        self.pg.checkpoint(issue).await
    }

    async fn clear_checkpoint(&self, issue: &IssueId) -> Result<(), LedgerError> {
        self.pg.clear_checkpoint(issue).await
    }
}

/// Aborts the task when dropped: a dropped attempt (lease lost, drain
/// over) must not keep running the issue.
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Where each job's configuration comes from: its repo in the `repos`
/// table and the configuration of the repo's mode (#24).
#[derive(Debug, Clone)]
pub struct RepoConfigs {
    modes: Modes,
    store: Store,
}

impl RepoConfigs {
    pub fn new(modes: Modes, store: Store) -> Self {
        Self { modes, store }
    }

    /// The repo and the configuration its jobs run with. `Rejected`, with
    /// the reason, when it cannot run: no such repo, no configuration for
    /// its mode, settings that do not build. `Infra` when the database
    /// failed.
    pub async fn resolve(&self, repo: RepoId) -> Result<RepoRun, Attempt> {
        self.modes
            .repo_run(&self.store, repo)
            .await
            .map_err(|e| match e {
                LifecycleError::Store(e) => Attempt::Infra(e.to_string()),
                other => Attempt::Rejected(other.to_string()),
            })
    }
}

/// What the jobs of one mode share: its provider and prices, checked at
/// start.
struct ModeRuntime {
    provider: Provider,
    prices: PriceTable,
}

impl ModeRuntime {
    /// The provider refuses what `name`'s residency does not allow (#592),
    /// on top of the check of its models when the mode was loaded.
    async fn new(name: &ModeName, mode: &ModeConfig, secrets: &Secrets) -> Result<Self, String> {
        let policy = mode.check(name).map_err(|e| e.to_string())?;
        let prices = PriceTable::load(&mode.run.pricing).map_err(|e| e.to_string())?;
        for model in [&mode.models.light, &mode.models.core, &mode.models.expert] {
            prices.price(&model.id).map_err(|e| e.to_string())?;
        }
        let provider = Provider::from_config_with_secrets(&mode.provider, secrets)
            .await
            .map_err(|e| e.to_string())?
            .with_policy(policy);
        Ok(Self { provider, prices })
    }
}

pub struct LifecycleRunner {
    configs: RepoConfigs,
    store: Store,
    ledger: RunLedger,
    profiles: Profiles,
    secrets: Secrets,
    /// Each configured mode's, by [`Modes::config`]'s name.
    runtimes: Vec<(ModeName, ModeRuntime)>,
    /// The instance's GitHub App (ADR 0017), for repos on the app path.
    github_app: Option<Arc<crate::github_app::AppHandle>>,
}

impl LifecycleRunner {
    /// The provider and prices of each configured mode, checked now: a
    /// mode that cannot run (its API key missing from `secrets`) fails the
    /// start, not its jobs.
    pub async fn new(store: Store, modes: Modes, secrets: Secrets) -> Result<Self, String> {
        let mut runtimes = Vec::new();
        for (name, mode) in modes.iter() {
            let runtime = ModeRuntime::new(name, mode, &secrets)
                .await
                .map_err(|e| format!("mode {name}: {e}"))?;
            runtimes.push((name.clone(), runtime));
        }
        Ok(Self {
            configs: RepoConfigs::new(modes, store.clone()),
            ledger: RunLedger::new(store.ledger()),
            store,
            profiles: Profiles::builtin().map_err(|e| e.to_string())?,
            secrets,
            runtimes,
            github_app: None,
        })
    }

    /// With the instance's GitHub App (ADR 0017): its repos' jobs take
    /// their tokens from it.
    pub fn with_github_app(self, app: Option<Arc<crate::github_app::AppHandle>>) -> Self {
        Self {
            github_app: app,
            ..self
        }
    }

    /// Where `config`'s job takes its GitHub tokens: the fork's secret on
    /// the token path (none when it opens no PR, as before), the app on
    /// the app path, whose API root the repo then uses.
    async fn token_source(
        &self,
        slug: &str,
        tenant: aegis_store::TenantId,
        config: &mut aegis_lifecycle::RunConfig,
    ) -> Result<TokenSource, Attempt> {
        let Some(connection) = &config.repo.app else {
            if !config.run.open_prs {
                return Ok(TokenSource::Static(String::new()));
            }
            let name = &config.repo.fork.token_env;
            let token = self.secret(slug, "the fork's token", name).await?;
            // A service principal's secret gives tokens, issued again
            // before each expires (#636, #643); the first one now, so a
            // wrong secret stops the job before it starts.
            let source = aegis_lifecycle::fork_token_source(&config.repo.fork, token.expose());
            source
                .token()
                .await
                .map_err(|e| Attempt::Infra(format!("repo `{slug}`: the fork's token: {e}")))?;
            return Ok(source);
        };
        let handle = self.github_app.as_ref().ok_or_else(|| {
            Attempt::Rejected(format!(
                "repo `{slug}` is on the GitHub App path: the instance has no `[github_app]`"
            ))
        })?;
        match &connection.api {
            Some(api) if api.trim_end_matches('/') != handle.api().trim_end_matches('/') => {
                return Err(Attempt::Rejected(format!(
                    "repo `{slug}`: its app API `{api}` is not the instance app's `{}`",
                    handle.api()
                )));
            }
            _ => config.repo.fork.api = handle.api().to_owned(),
        }
        // An installation suspended or removed: no job, with the reason
        // its connection page gives too (ADR 0017 §5).
        let (owner, name) = (&config.repo.fork.owner, &config.repo.fork.name);
        let state = self
            .store
            .app_on_repo(owner, name)
            .await
            .map_err(|e| Attempt::Infra(e.to_string()))?;
        if let Some(why) = state.and_then(|s| s.refusal(&format!("{owner}/{name}"))) {
            return Err(Attempt::Rejected(format!("repo `{slug}`: {why}")));
        }
        let app = handle.app().await.map_err(Attempt::Rejected)?;
        Ok(TokenSource::App {
            app,
            owner: config.repo.fork.owner.clone(),
            repo: config.repo.fork.name.clone(),
            use_: TokenUse::Publish,
            // The app's gate gives tokens only for the tenant its
            // installation is bound to (ADR 0017 §6).
            holder: Some(tenant.0),
        })
    }

    /// The runtime of `mode`, by the name [`Modes::config`] finds it
    /// under (`_` and `-` alike).
    fn runtime(&self, mode: &ModeName) -> Result<&ModeRuntime, Attempt> {
        let key = mode.key();
        self.runtimes
            .iter()
            .find(|(name, _)| name.key() == key)
            .map(|(_, runtime)| runtime)
            .ok_or_else(|| Attempt::Rejected(format!("no configuration for mode `{mode}`")))
    }

    /// Secret `name` for repo `slug`'s job: `Rejected` when the store has
    /// none, `Infra` when it cannot be read.
    async fn secret(&self, slug: &str, what: &str, name: &str) -> Result<Secret, Attempt> {
        match self.secrets.get_or_load(name).await {
            Ok(Some(secret)) => Ok(secret),
            Ok(None) => Err(Attempt::Rejected(format!(
                "repo `{slug}`: no secret {name} ({what}) in {}",
                self.secrets.source()
            ))),
            Err(e) => Err(Attempt::Infra(e.to_string())),
        }
    }

    /// One attempt at `claim`'s job: its repo's configuration checked,
    /// its lane found, its issue read, the lane run, and its follow-up.
    async fn attempt(&self, claim: &Claim, cancel: CancellationToken) -> Result<Attempt, Attempt> {
        let job = &claim.job;
        let RepoRun { repo, mut config } = self.configs.resolve(job.repo_id).await?;
        // A shadow job (#699) pushes nothing and opens no PR: it runs as a
        // dry run, and ends `shadowed` where it would open the PR.
        if job.shadow {
            config.run.open_prs = false;
            config.run.shadow = true;
        }
        let span = tracing::Span::current();
        span.record("repo", repo.slug.as_str());
        span.record("language", repo.language.as_str());
        let runtime = self.runtime(&repo.mode)?;
        config
            .check_aci_bin()
            .and_then(|()| config.check_codebase_memory())
            .map_err(|e| Attempt::Rejected(e.to_string()))?;
        if let Some(ended) = self.over_budget(job, &repo.slug, &config).await? {
            return Ok(ended);
        }
        let waiting = self.waiting_lanes(job).await?;
        if let Some(ended) = self.ended_earlier(job, &waiting).await? {
            return Ok(ended);
        }
        let github = self
            .token_source(&repo.slug, repo.tenant_id, &mut config)
            .await?;
        self.checkout(&repo, &mut config, &github).await?;
        let found = self.found_lanes(job, &config, &github, waiting).await?;
        let issue = self
            .job_issue(job, &repo, &config, &github, found.review_root())
            .await?;
        let lanes = match found.round {
            Some(_) => found,
            None => Candidates {
                task: self.feature_task(job).await?,
                ..found
            },
        };
        let publishing = Publishing::of(&config, &github);
        let platform = self.platform(&repo, config, runtime, github);
        let _tag = self.ledger.tag(job.ledger_key.clone(), claim.run.id);
        let lane = lanes.into_lane();
        tracing::debug!(lane = ?lane.kind(), "the job's lane");
        let (run, follow_up) = lane.start(platform, issue, cancel);
        let report = run_to_end(run).await?;
        follow_up
            .after(&self.store, job, &report, &publishing)
            .await;
        Ok(Attempt::Ended {
            outcome: report.outcome,
            reason: report.reason,
            pr_url: report.pr_url,
            patch: report.patch,
            diagnosis: report.diagnosis,
        })
    }

    /// The job's end when its repo's own budget, which may be below the
    /// worker's cap, is spent.
    async fn over_budget(
        &self,
        job: &Job,
        slug: &str,
        config: &aegis_lifecycle::RunConfig,
    ) -> Result<Option<Attempt>, Attempt> {
        let spent = self
            .store
            .job_spent(&job.ledger_key)
            .await
            .map_err(|e| Attempt::Infra(e.to_string()))?;
        let budget = config.budget.max_cost_usd;
        Ok(config.budget.cost_spent(spent).then(|| {
            ended(
                Outcome::StoppedBudget,
                format!("repo `{slug}`'s budget of ${budget:.2} is spent: ${spent:.2}"),
            )
        }))
    }

    /// An earlier attempt may have closed the ledger before its worker
    /// died: its outcome is the job's, unless the job goes on after its
    /// approval.
    async fn ended_earlier(
        &self,
        job: &Job,
        waiting: &Candidates,
    ) -> Result<Option<Attempt>, Attempt> {
        let events = self
            .ledger
            .events(&job.ledger_key)
            .await
            .map_err(|e| Attempt::Infra(e.to_string()))?;
        let ended_as = IssueRecord::from_events(job.ledger_key.clone(), &events).outcome;
        let goes_on =
            ended_as == Some(Outcome::AwaitingApproval) && waiting.goes_on_after_approval();
        Ok(ended_as
            .filter(|_| !goes_on)
            .map(|outcome| ended(outcome, "ended by an earlier attempt")))
    }

    /// The main branch as it is now, not as the clone last saw it; a
    /// worker on a new machine makes the clone (#234). Then Sonar's token,
    /// when the repo has a Sonar project.
    async fn checkout(
        &self,
        repo: &aegis_store::Repo,
        config: &mut aegis_lifecycle::RunConfig,
        github: &TokenSource,
    ) -> Result<(), Attempt> {
        let read_token = self.read_token(config, github).await?;
        aegis_lifecycle::clone::prepare_async(
            &config.repo.path,
            &repo.url,
            &config.repo.base,
            read_token
                .as_deref()
                .map(|t| (git_user(&config.repo.fork), t)),
        )
        .await
        // The remote may be back for the next attempt.
        .map_err(|e| Attempt::Infra(format!("updating the clone of {}: {e}", repo.url)))?;
        if let Some(sonar) = &mut config.sonar {
            let name = &sonar.token_env;
            sonar.token = Some(self.secret(&repo.slug, "Sonar's token", name).await?);
        }
        Ok(())
    }

    /// The token the clone is fetched with: the app's or a service
    /// principal's, the fork's own, or none when it has none.
    async fn read_token(
        &self,
        config: &aegis_lifecycle::RunConfig,
        github: &TokenSource,
    ) -> Result<Option<String>, Attempt> {
        match github {
            TokenSource::App { .. } | TokenSource::Entra(_) => {
                Ok(Some(use_token(github, TokenUse::Read).await?))
            }
            TokenSource::Static(t) if !t.is_empty() => Ok(Some(t.clone())),
            TokenSource::Static(_) => {
                let secret = self
                    .secrets
                    .get_or_load(&config.repo.fork.token_env)
                    .await
                    .map_err(|e| Attempt::Infra(e.to_string()))?;
                match secret {
                    Some(secret) => aegis_lifecycle::fork_token(&config.repo.fork, secret.expose())
                        .await
                        .map(Some)
                        .map_err(|e| Attempt::Infra(e.to_string())),
                    None => Ok(None),
                }
            }
        }
    }

    /// The platform the job's lane runs on: its mode's provider, observed
    /// under the repo's slug and language (#32), and the job's ledger.
    fn platform(
        &self,
        repo: &aegis_store::Repo,
        config: aegis_lifecycle::RunConfig,
        runtime: &ModeRuntime,
        github: TokenSource,
    ) -> JobPlatform {
        let tiers = [
            (&config.models.light, "light"),
            (&config.models.core, "core"),
            (&config.models.expert, "expert"),
        ]
        .map(|(model, tier)| (model.id.clone(), tier))
        .to_vec();
        let observer = JobObserver::new(&repo.slug, &repo.language, tiers);
        Arc::new(Platform {
            config,
            provider: Observed::new(runtime.provider.clone(), observer),
            store: self.ledger.clone(),
            prices: runtime.prices.clone(),
            profiles: self.profiles.clone(),
            github,
        })
    }
}

/// Who the fork's token is sent as to git: its platform's user (#252).
fn git_user(fork: &aegis_lifecycle::ForkConfig) -> &'static str {
    match fork.platform {
        ForkPlatform::GitHub => aegis_pr::GITHUB_USER,
        ForkPlatform::GitLab => aegis_pr::GITLAB_USER,
        ForkPlatform::Bitbucket => aegis_pr::BITBUCKET_USER,
        ForkPlatform::BitbucketDataCenter => aegis_pr::BEARER_USER,
        ForkPlatform::AzureDevOps => aegis_pr::AZURE_DEVOPS_USER,
    }
}

/// An attempt that ended without running a lane.
fn ended(outcome: Outcome, reason: impl Into<String>) -> Attempt {
    Attempt::Ended {
        outcome,
        reason: Some(reason.into()),
        pr_url: None,
        patch: None,
        diagnosis: None,
    }
}

/// A lane's run in its own task, in the attempt's span; dropped with the
/// attempt, it is aborted.
async fn run_to_end(run: LaneRun) -> Result<aegis_lifecycle::IssueReport, Attempt> {
    let mut task = AbortOnDrop(tokio::spawn(run.in_current_span()));
    match (&mut task.0).await {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(e)) => Err(Attempt::Infra(e.to_string())),
        Err(e) => Err(Attempt::Infra(format!("the job panicked: {e}"))),
    }
}

/// A feature's task the store could not give: out of reach, or missing.
fn task_error(e: crate::feature_gate::TaskError) -> Attempt {
    match e {
        crate::feature_gate::TaskError::Store(e) => Attempt::Infra(e.to_string()),
        crate::feature_gate::TaskError::Refused(why) => Attempt::Rejected(why),
    }
}

/// A token of `source` for `use_`, asked for now: the fixed one on the
/// token path, a fresh installation token on the app path. GitHub out of
/// reach is the infrastructure's; a refusal (the app not installed, the
/// repo taken off it) is the job's.
async fn use_token(source: &TokenSource, use_: TokenUse) -> Result<String, Attempt> {
    source.for_use(use_).token().await.map_err(|e| match &e {
        PrError::Http(_) => Attempt::Infra(e.to_string()),
        PrError::GitHub { status, .. } | PrError::AzureDevOps { status, .. }
            if *status == 0 || *status == 429 || *status >= 500 =>
        {
            Attempt::Infra(e.to_string())
        }
        _ => Attempt::Rejected(e.to_string()),
    })
}

impl JobRunner for LifecycleRunner {
    async fn run(&self, claim: &Claim, cancel: CancellationToken) -> Attempt {
        self.attempt(claim, cancel).await.unwrap_or_else(|a| a)
    }
}

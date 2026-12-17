//! `aegis-server`: the API, the workers, or both (ADR 0003 §1).
//!
//! ```text
//! aegis-server --config config/server.toml [--role api|worker|all]
//! aegis-server --config <file> grant|revoke|token|revoke-tokens|revoke-sessions …
//! aegis-server --config <file> repo add|update|show|list …
//! aegis-server --config <file> pause-all [--emergency] [--reason …] | resume-all
//! aegis-server --config <file> tenant add|list|limits|admin|revoke-admin|move …
//! ```
//!
//! Secrets come from `[secrets]` (#30): AWS Secrets Manager, or the
//! environment for dev and tests. The database is the secret
//! `AEGIS_DATABASE_URL`; its schema is brought up to date on start. A
//! missing required secret stops the start, naming it. SIGTERM or Ctrl-C:
//! the API stops taking requests, the worker claims nothing more and
//! drains (`worker.drain_s`). Logs are JSON lines on stderr, filtered by
//! `RUST_LOG` (default `info`); each job's lines carry its id ([`logs`]).
//! Every role serves `/metrics` on `[metrics] listen` (#32).
//!
//! [`logs`]: aegis_server::logs
//!
//! Webhooks (#25) at `/webhooks/github` and `/webhooks/gitlab`, each open
//! once its secret is in the store: `AEGIS_GITHUB_WEBHOOK_SECRET`,
//! `AEGIS_GITLAB_WEBHOOK_TOKEN`; the trigger label is the variable
//! `AEGIS_WEBHOOK_LABEL` (`aegis`), the body limit `AEGIS_WEBHOOK_MAX_BODY_BYTES`
//! (1 MiB). Workers comment on a GitHub issue when
//! its job ends if the store has `AEGIS_GITHUB_COMMENT_TOKEN` (API root:
//! the variable `AEGIS_GITHUB_API`), on a GitLab issue if it has
//! `AEGIS_GITLAB_COMMENT_TOKEN` (API root: `AEGIS_GITLAB_API`, by default
//! `https://gitlab.com/api/v4`). The API role polls the Jira and Backlog
//! filters of the repos whose settings have a `tracker` every
//! `trackers.poll_s`, one process per period; workers report on those
//! tickets (#26), with the secret each tracker's `token_env` names. It
//! also polls the Sonar project of each repo with `sonar_poll` in its
//! settings on that repo's schedule, looking every `sonar.check_s` which
//! are due; new warnings become a batch job (#27).
//! Sign-in (#29): `[auth]` in the
//! configuration; the API needs the secrets `AEGIS_SESSION_KEY` and, with
//! `[auth.oidc]`, `AEGIS_OIDC_CLIENT_SECRET`. Slack and Teams are told of
//! jobs' ends through the webhooks of `[[chatops.channels]]` (#594), whose
//! URLs are the secrets each `webhook_env` names.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use aegis_lifecycle::Modes;
use aegis_server::auth::{self, Auth};
use aegis_server::chatops::ChatNotifier;
use aegis_server::config::ServerConfig;
use aegis_server::lifecycle::LifecycleRunner;
use aegis_server::locale::Locales;
use aegis_server::notifier::CompositeNotifier;
use aegis_server::secrets::{self, DATABASE_URL};
use aegis_server::tracker::{self, TrackerNotifier};
use aegis_server::webhook::{GitHubNotifier, GitLabNotifier};
use aegis_server::{
    Role, api, cache_sweeper, metrics, pause_all, repo_cli, sonar, tenant_cli, worker,
};
use aegis_store::Store;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const USAGE: &str = "usage: aegis-server --config <file> [--role api|worker|all]";

#[derive(Debug)]
struct Args {
    config: PathBuf,
    role: Role,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut config = None;
    let mut role = Role::All;
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--config" => config = Some(PathBuf::from(value()?)),
            "--role" => {
                let text = value()?;
                role = Role::parse(&text).ok_or_else(|| format!("unknown role `{text}`"))?;
            }
            "--help" | "-h" => return Err(USAGE.into()),
            _ => return Err(format!("unknown argument `{flag}`")),
        }
    }
    Ok(Args {
        config: config.ok_or("--config is required")?,
        role,
    })
}

/// Unique per process, also across machines sharing the database.
fn worker_id() -> String {
    let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "aegis".into());
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!("{host}-{}-{started}", std::process::id())
}

fn on_shutdown_signal() -> CancellationToken {
    let shutdown = CancellationToken::new();
    let token = shutdown.clone();
    tokio::spawn(async move {
        let terminate = async {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                match signal(SignalKind::terminate()) {
                    Ok(mut s) => {
                        s.recv().await;
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "cannot listen for SIGTERM");
                        std::future::pending::<()>().await;
                    }
                }
            }
            #[cfg(not(unix))]
            std::future::pending::<()>().await;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            () = terminate => {}
        }
        tracing::info!("shutting down");
        token.cancel();
    });
    shutdown
}

/// The configuration of each mode in `[modes]`, relative paths in them
/// taken from here: [`ServerConfig::load_modes`].
fn modes(config: &ServerConfig) -> Result<Modes, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
    config.load_modes(&cwd)
}

/// The instance's GitHub App (ADR 0017), when `[github_app]` is set.
fn github_app(
    config: &ServerConfig,
    secrets: &aegis_secrets::Secrets,
    store: &Store,
) -> Result<Option<Arc<aegis_server::github_app::AppHandle>>, String> {
    config
        .github_app
        .clone()
        .map(|section| {
            aegis_server::github_app::AppHandle::new(section, secrets.clone())
                .map(|h| Arc::new(h.with_store(store.clone())))
        })
        .transpose()
}

async fn run(args: Args) -> Result<(), String> {
    let config = ServerConfig::load(&args.config)?;
    let section = secrets::section(config.secrets.as_ref())?;
    let secrets = section.open(config.modes.contains("customer-jp")).await?;
    secrets::load_at_start(&secrets, args.role, config.github_app.as_ref()).await?;
    if args.role.serves_api() {
        auth::load_at_start(&secrets, &config.auth).await?;
    }
    secrets::install(&secrets);
    let url = secrets
        .get(DATABASE_URL)
        .ok_or_else(|| format!("{DATABASE_URL}: not loaded"))?;
    // The platform's own work (#849): the worker, webhooks, sign-in and
    // metrics. The API's router takes an unscoped copy for its requests.
    let store = Store::connect_pooled(url.expose(), &config.database.pool())
        .await
        .map_err(|e| format!("{DATABASE_URL}: {e}"))?
        .system()
        .with_budget(config.budget_rules())
        .await
        .map_err(|e| format!("[budget]: {e}"))?
        .with_max_review_rounds(config.reviews.max_rounds)
        .with_sla_aging(std::time::Duration::from_secs(config.worker.sla_aging_s));
    let shutdown = on_shutdown_signal();
    let mut parts: JoinSet<Result<(), String>> = JoinSet::new();
    let refresh = secrets::keep_fresh(
        secrets.clone(),
        store.clone(),
        section.refresh_every(),
        shutdown.clone(),
    );
    tokio::spawn(refresh);

    {
        let (store, shutdown) = (store.clone(), shutdown.clone());
        let listen = config.metrics.listen;
        parts.spawn(async move { metrics::serve(listen, store, shutdown).await });
    }
    if args.role.runs_jobs() {
        // Checked before the API opens: a worker that cannot run jobs is
        // a configuration error, not a silent queue.
        let runner = LifecycleRunner::new(store.clone(), modes(&config)?, secrets.clone())
            .await?
            .with_github_app(github_app(&config, &secrets, &store)?);
        let locales = Locales::new(store.clone(), config.web.default_locale);
        // Each job's end, told on its issue and in its channels (#825).
        let github = GitHubNotifier::from_secrets(&secrets)
            .await?
            .with_app(github_app(&config, &secrets, &store)?, store.clone())
            .with_locales(locales.clone());
        let gitlab = GitLabNotifier::from_secrets(&secrets)
            .await?
            .with_locales(locales.clone());
        let tracker = TrackerNotifier::new(store.clone(), secrets.clone()).with_locales(locales);
        // Slack and Teams (#594), when `[chatops]` has channels.
        let chat = ChatNotifier::from_section(&config.chatops, store.clone(), &secrets).await?;
        let notifier = Arc::new(
            CompositeNotifier::new()
                .with("github", github)
                .with("gitlab", gitlab)
                .with("tracker", tracker)
                .with("chatops", chat),
        );
        // The caches and worktrees on this worker's disk (#593).
        {
            let state_dirs: Vec<PathBuf> = {
                let modes = modes(&config)?;
                modes
                    .iter()
                    .map(|(_, mode)| mode.run.state_dir.clone())
                    .collect()
            };
            let sweep = cache_sweeper::run_sweeper(
                store.clone(),
                state_dirs,
                config.cache_rules(),
                shutdown.clone(),
            );
            parts.spawn(async move {
                sweep.await;
                Ok(())
            });
        }
        let worker_config = config.worker(worker_id());
        let (store, shutdown) = (store.clone(), shutdown.clone());
        parts.spawn(async move {
            worker::run_worker_notifying(
                store,
                Arc::new(runner),
                notifier,
                worker_config,
                shutdown,
            )
            .await;
            Ok(())
        });
    }
    if args.role.serves_api() && config.trackers.poll_s > 0 {
        let poller = tracker::run_poller(
            store.clone(),
            secrets.clone(),
            TrackerNotifier::new(store.clone(), secrets.clone())
                .with_locales(Locales::new(store.clone(), config.web.default_locale)),
            std::time::Duration::from_secs(config.trackers.poll_s),
            shutdown.clone(),
        );
        parts.spawn(async move {
            poller.await;
            Ok(())
        });
    }
    if args.role.serves_api() && config.sonar.check_s > 0 {
        let poller = sonar::run_poller(
            store.clone(),
            secrets.clone(),
            std::time::Duration::from_secs(config.sonar.check_s),
            shutdown.clone(),
        );
        parts.spawn(async move {
            poller.await;
            Ok(())
        });
    }
    if args.role.serves_api() && config.deprecations.check_s > 0 {
        let poller = aegis_server::deprecations::run_poller(
            store.clone(),
            std::time::Duration::from_secs(config.deprecations.check_s),
            shutdown.clone(),
        );
        parts.spawn(async move {
            poller.await;
            Ok(())
        });
    }
    if args.role.serves_api() && config.apm.check_s > 0 {
        let checker = aegis_server::anomaly::run_checker(
            store.clone(),
            secrets.clone(),
            std::time::Duration::from_secs(config.apm.check_s),
            shutdown.clone(),
        );
        parts.spawn(async move {
            checker.await;
            Ok(())
        });
    }
    if args.role.serves_api() {
        let listener = tokio::net::TcpListener::bind(config.api.listen)
            .await
            .map_err(|e| format!("listen on {}: {e}", config.api.listen))?;
        tracing::info!(listen = %config.api.listen, "API listening");
        let auth = Auth::new(store.clone(), config.auth.clone(), secrets.clone())?
            .with_default_locale(config.web.default_locale);
        // The admin pages add and change repos against the modes (#330); an
        // API that cannot load them still serves everything else.
        let repos = match modes(&config) {
            Ok(modes) => Some(
                aegis_server::web::RepoAdmin::new(modes, secrets.clone())
                    .with_webhook_making(config.web.make_webhooks)
                    .with_github_app(github_app(&config, &secrets, &store)?)
                    .with_eol(config.eol.clone()),
            ),
            Err(e) => {
                tracing::warn!(error = %e, "repos cannot be added or changed from the pages");
                None
            }
        };
        let app = api::router_with(store.clone(), auth, repos);
        let shutdown = shutdown.clone();
        parts.spawn(async move {
            // The peer's address for the limit of failed requests (#173).
            let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
            axum::serve(listener, app)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await
                .map_err(|e| format!("API: {e}"))
        });
    }

    let mut result = Ok(());
    while let Some(done) = parts.join_next().await {
        let done = done.map_err(|e| format!("a part of the server panicked: {e}"))?;
        if let Err(e) = done {
            // One part failing stops the others.
            shutdown.cancel();
            result = Err(e);
        }
    }
    store.close().await;
    result
}

/// Roles, tokens and sessions ([`auth::cli`]), registered repos
/// ([`repo_cli`]), pausing every agent ([`pause_all`]): straight to the
/// database, whose URL comes from the configuration's secret store.
async fn run_command(config_path: &std::path::Path, argv: &[String]) -> ExitCode {
    let done = async {
        let config = ServerConfig::load(config_path)?;
        let section = secrets::section(config.secrets.as_ref())?;
        let secrets = section.open(config.modes.contains("customer-jp")).await?;
        secrets
            .require(&[DATABASE_URL])
            .await
            .map_err(|e| e.to_string())?;
        let url = secrets
            .get(DATABASE_URL)
            .ok_or_else(|| format!("{DATABASE_URL}: not loaded"))?;
        let store = Store::connect(url.expose())
            .await
            .map_err(|e| format!("{DATABASE_URL}: {e}"))?
            .system();
        let out = if pause_all::is_command(&argv[0]) {
            pause_all::run(&store, argv).await
        } else if tenant_cli::is_command(&argv[0]) {
            tenant_cli::run(&store, &argv[1..]).await
        } else if repo_cli::is_command(&argv[0]) {
            match modes(&config) {
                Ok(modes) => match github_app(&config, &secrets, &store) {
                    Ok(app) => {
                        repo_cli::run(&store, &modes, &secrets, app.as_deref(), &argv[1..]).await
                    }
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            }
        } else {
            auth::cli::run(&store, config_path, argv).await
        };
        store.close().await;
        out
    };
    match done.await {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("aegis-server: {e}");
            ExitCode::from(2)
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    // Before anything is created: serving and commands alike (#558).
    #[cfg(unix)]
    aegis_server::umask::tighten();
    let logs =
        aegis_server::logs::subscriber(std::io::stderr, aegis_server::logs::filter_from_env());
    if let Err(e) = tracing::subscriber::set_global_default(logs) {
        eprintln!("aegis-server: logs: {e}");
        return ExitCode::FAILURE;
    }
    // What a killed run of an earlier process left on the daemon goes at
    // this process's first use of it (#873).
    aegis_lifecycle::sweep_orphans_on_first_use();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let ["--config", config, command, ..] =
        argv.iter().map(String::as_str).collect::<Vec<_>>()[..]
        && (auth::cli::is_command(command)
            || repo_cli::is_command(command)
            || pause_all::is_command(command)
            || tenant_cli::is_command(command))
    {
        return run_command(std::path::Path::new(config), &argv[2..]).await;
    }
    let args = match parse_args(argv.into_iter()) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("aegis-server: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "aegis-server stopped");
            eprintln!("aegis-server: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Result<Args, String> {
        parse_args(text.split_whitespace().map(String::from))
    }

    #[test]
    fn the_role_defaults_to_all() {
        let a = args("--config c.toml").unwrap();
        assert_eq!((a.config, a.role), (PathBuf::from("c.toml"), Role::All));
        assert_eq!(args("--config c --role worker").unwrap().role, Role::Worker);
        assert!(args("--config c --role web").is_err());
        assert!(args("--role api").is_err());
    }
}

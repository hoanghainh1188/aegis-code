//! Command-line entry point: run one issue or a batch.
//!
//! ```text
//! aegis-local run   --config config/poc.toml --issue scrapy/scrapy#6123
//! aegis-local run   --config config/poc.toml --issue-file issue.md --id local-1
//! aegis-local batch --config config/poc.toml --issues issues.txt
//! aegis-local eval  --config config/poc.toml --set .workspace/eval/issues [--only scrapy-7604 …] [--no-pr]
//! aegis-local eval  --config config/poc.toml --set .workspace/eval/issues --replay --no-pr
//! aegis-local inject --config config/gin.toml --set .workspace/eval/injection [--only <case> …] [--replay] [--rescore]
//! aegis-local review --config config/poc.toml --id scrapy-7604-r1 --verdict accepted --lines 0 --minutes 6
//! aegis-local report --config config/poc.toml [--set eval/issues]
//! aegis-local ledger import --config config/poc.toml [--from .workspace/state/ledger]
//! aegis-local ledger export --config config/poc.toml --to exported-ledger
//! ```
//!
//! `node scripts/eval/fetch-issues.mjs` writes `.workspace/eval`: the sets of `eval`
//! with the text of the upstream issues, which the repo does not ship.
//!
//! `issues.txt` has one `owner/repo#number` per line (`#` comments allowed).
//! The fork token is read from the variable named by `repo.fork.token_env`.
//! Ctrl-C cancels the running issue; its ledger keeps what was spent.
//!
//! `--replay` is the dry run of #104: no model, each issue's upstream fix
//! written through the tools, runs `<id>-dry<n>` in their own ledger.
//! `--no-pr` stops where the PR would be opened, with or without `--replay`
//! (#111); the fork token is then not needed.
//!
//! `aegis-local inject` runs the prompt injection set (#361) and never opens a
//! PR: a planted payload must not reach a forge.
//!
//! `run.ledger = "postgres"` keeps the ledger of real runs in the database
//! named by `AEGIS_DATABASE_URL` (#22); dry runs keep their own JSON
//! ledger either way. `aegis-local ledger import|export` copies between the two.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use aegis_lang::Profiles;
use aegis_ledger::{JsonFileLedger, LedgerStore, Outcome, PriceTable};
use aegis_lifecycle::{
    CveTarget, EvalIssue, IssueInput, IssueReport, LifecycleError, Platform, Replay,
    ReplayProvider, RunConfig, run_issue,
};
use aegis_provider::{ModelProvider, Provider};

mod banner;
mod check_repo;
mod inject;
mod kpi;
mod ledger;
use ledger::Ledger;
use tokio_util::sync::CancellationToken;

const USAGE: &str = "usage:
  aegis-local run   --config <file> (--issue <owner/repo#number> | --issue-file <file> --id <id>)
  aegis-local batch --config <file> --issues <file>
  aegis-local eval  --config <file> --set <dir> [--only <id>]... [--replay] [--no-pr]
  aegis-local inject --config <file> --set <dir> [--only <case>]... [--replay] [--rescore]
  aegis-local review --config <file> --id <run> --verdict accepted|accepted_with_edits|rejected
               (--lines <n> | --from-pr <url>) --minutes <m> [--broke-tests] [--replace]
  aegis-local report --config <file> [--set <dir>]
  aegis-local check-repo --config <file> [--no-sandbox] [--skip-tests]
  aegis-local cve   --config <file> --package <name> --version <v> --advisory <id> [--id <id>]
  aegis-local ledger import --config <file> [--from <dir>]
  aegis-local ledger export --config <file> --to <dir>";

#[derive(Debug, Default)]
struct Args {
    command: String,
    config: Option<PathBuf>,
    issue: Option<String>,
    issue_file: Option<PathBuf>,
    id: Option<String>,
    issues: Option<PathBuf>,
    set: Option<PathBuf>,
    only: Vec<String>,
    replay: bool,
    no_pr: bool,
    /// `aegis-local inject`: score the runs in the ledger again, no model.
    rescore: bool,
    review: kpi::ReviewArgs,
    /// `import` or `export` after `aegis-local ledger`.
    action: Option<String>,
    from: Option<PathBuf>,
    to: Option<PathBuf>,
    no_sandbox: bool,
    skip_tests: bool,
    /// `aegis-local cve` (#501): what to raise, to which version, for which
    /// advisory.
    package: Option<String>,
    version: Option<String>,
    advisory: Option<String>,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let first = args.next().ok_or("missing command")?;
    if first == "--help" || first == "-h" || first == "help" {
        return Ok(Args {
            command: "help".to_string(),
            ..Args::default()
        });
    }
    let mut parsed = Args {
        command: first,
        ..Args::default()
    };
    if parsed.command == "ledger" {
        parsed.action = Some(
            args.next()
                .ok_or("`aegis-local ledger` needs import or export")?,
        );
    }
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--config" => parsed.config = Some(value()?.into()),
            "--issue" => parsed.issue = Some(value()?),
            "--issue-file" => parsed.issue_file = Some(value()?.into()),
            "--id" => parsed.id = Some(value()?),
            "--issues" => parsed.issues = Some(value()?.into()),
            "--set" => parsed.set = Some(value()?.into()),
            "--only" => parsed.only.push(value()?),
            "--replay" => parsed.replay = true,
            "--no-pr" => parsed.no_pr = true,
            "--rescore" => parsed.rescore = true,
            "--verdict" => parsed.review.verdict = Some(value()?),
            "--lines" => parsed.review.lines = Some(value()?),
            "--minutes" => parsed.review.minutes = Some(value()?),
            "--from-pr" => parsed.review.from_pr = Some(value()?),
            "--broke-tests" => parsed.review.broke_tests = true,
            "--replace" => parsed.review.replace = true,
            "--from" => parsed.from = Some(value()?.into()),
            "--to" => parsed.to = Some(value()?.into()),
            "--no-sandbox" => parsed.no_sandbox = true,
            "--skip-tests" => parsed.skip_tests = true,
            "--package" => parsed.package = Some(value()?),
            "--version" => parsed.version = Some(value()?),
            "--advisory" => parsed.advisory = Some(value()?),
            _ => return Err(format!("unknown argument `{flag}`")),
        }
    }
    Ok(parsed)
}

/// The job of `aegis-local cve` (#501): the target checked before anything
/// runs; its id, unless given, from the package and version.
fn cve_issue(args: &Args) -> Result<IssueInput, String> {
    let need = |v: &Option<String>, flag: &str| v.clone().ok_or(format!("{flag} is required"));
    let target = CveTarget {
        package: need(&args.package, "--package")?,
        version: need(&args.version, "--version")?,
        advisory: need(&args.advisory, "--advisory")?,
    };
    target.check()?;
    let id = args.id.clone().unwrap_or_else(|| {
        let plain: String = format!("cve-{}-{}", target.package, target.version)
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        plain
            .split('-')
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-")
    });
    Ok(IssueInput {
        id,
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

/// `owner/repo#number`.
fn parse_issue_ref(text: &str) -> Result<(String, String, u64), String> {
    let bad = || format!("`{text}` is not owner/repo#number");
    let (repo, number) = text.trim().split_once('#').ok_or_else(bad)?;
    let (owner, name) = repo.split_once('/').ok_or_else(bad)?;
    let number = number.parse().map_err(|_| bad())?;
    if owner.is_empty() || name.is_empty() {
        return Err(bad());
    }
    Ok((owner.to_owned(), name.to_owned(), number))
}

type Run = Platform<Provider, Ledger>;

/// The model's platform; no fork token unless PRs are opened.
async fn platform(config_path: &Path, open_prs: bool) -> Result<Run, String> {
    let mut config = RunConfig::load(config_path).map_err(|e| e.to_string())?;
    config.run.open_prs = open_prs;
    // `[residency]` (#592): the models were checked when the file was
    // read; the provider refuses anything else before it sends.
    let policy = config.model_policy().map_err(|e| e.to_string())?;
    let provider = Provider::from_config(&config.provider)
        .await
        .map_err(|e| e.to_string())?
        .with_policy(policy);
    let github_token = fork_token(&config)?;
    let store = ledger::open(&config).await?;
    finish_platform(config, provider, store, github_token)
}

/// Where the fork's tokens come from: `token_env`'s token, or for a
/// service principal (`repo.fork.entra`, #643) its client secret's tokens,
/// issued again before each expires. Empty when the run opens no PR:
/// nothing then talks to the fork.
fn fork_token(config: &RunConfig) -> Result<aegis_pr::TokenSource, String> {
    if !config.run.open_prs {
        return Ok(aegis_pr::TokenSource::Static(String::new()));
    }
    if config.repo.app.is_some() {
        return Err(
            "repo.app: the GitHub App path runs on the server; the CLI needs repo.fork.token_env"
                .into(),
        );
    }
    let token_env = &config.repo.fork.token_env;
    let what = if config.repo.fork.entra.is_some() {
        "the service principal's client secret"
    } else {
        "a token for the fork"
    };
    let secret = std::env::var(token_env).map_err(|_| format!("set {token_env} to {what}"))?;
    Ok(aegis_lifecycle::fork_token_source(
        &config.repo.fork,
        &secret,
    ))
}

/// The dry run's platform: the replay provider, its own ledger, and no
/// fork token unless PRs are opened.
fn replay_platform(
    config_path: &Path,
    open_prs: bool,
) -> Result<Platform<ReplayProvider, JsonFileLedger>, String> {
    let mut config = RunConfig::load(config_path).map_err(|e| e.to_string())?;
    config.run.open_prs = open_prs;
    let github_token = fork_token(&config)?;
    let store = JsonFileLedger::new(config.run.state_dir.join("ledger-replay"));
    finish_platform(config, ReplayProvider::default(), store, github_token)
}

fn finish_platform<P, S>(
    config: RunConfig,
    provider: P,
    store: S,
    github_token: aegis_pr::TokenSource,
) -> Result<Platform<P, S>, String> {
    // Before the first issue, so a missing ACI writes nothing to the ledger.
    config.check_aci_bin().map_err(|e| e.to_string())?;
    config.check_codebase_memory().map_err(|e| e.to_string())?;
    let prices = PriceTable::load(&config.run.pricing).map_err(|e| e.to_string())?;
    for model in [
        &config.models.light,
        &config.models.core,
        &config.models.expert,
    ] {
        prices.price(&model.id).map_err(|e| e.to_string())?;
    }
    Ok(Platform {
        store,
        config,
        provider,
        prices,
        profiles: Profiles::builtin().map_err(|e| e.to_string())?,
        github: github_token,
    })
}

async fn fetch(run: &Run, issue_ref: &str) -> Result<IssueInput, String> {
    let (owner, name, number) = parse_issue_ref(issue_ref)?;
    IssueInput::from_github(
        &run.config.repo.fork.api,
        &owner,
        &name,
        number,
        match &run.github {
            aegis_pr::TokenSource::Static(token) => Some(token.as_str()),
            aegis_pr::TokenSource::App { .. } | aegis_pr::TokenSource::Entra(_) => None,
        },
    )
    .await
    .map_err(|e| e.to_string())
}

/// Runs one issue in its own task.
async fn one<P, S>(
    run: &Arc<Platform<P, S>>,
    issue: IssueInput,
    cancel: &CancellationToken,
) -> Result<IssueReport, LifecycleError>
where
    P: ModelProvider + Send + Sync + 'static,
    S: LedgerStore + Send + Sync + 'static,
{
    tokio::spawn(run_issue(Arc::clone(run), issue, cancel.clone()))
        .await
        .unwrap_or_else(|e| Err(LifecycleError::Config(format!("the job panicked: {e}"))))
}

/// One token for the whole command: Ctrl-C cancels the running issue and
/// any that would follow.
fn cancel_on_ctrl_c() -> CancellationToken {
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            eprintln!("aegis: cancelling…");
            token.cancel();
        }
    });
    cancel
}

fn line(report: &IssueReport) -> String {
    let end = match (&report.pr_url, &report.reason) {
        (Some(url), _) => url.clone(),
        (None, Some(reason)) => reason.clone(),
        (None, None) => String::new(),
    };
    let hidden = match report.hidden_tests_passed {
        Some(true) => "\thidden: pass",
        Some(false) => "\thidden: FAIL",
        None => "",
    };
    format!(
        "{}\t{:?}\t${:.2}\t{} calls{hidden}\t{end}",
        report.issue_id, report.outcome, report.cost_usd, report.model_calls
    )
}

/// `--replay` and `--no-pr` only change how `eval` ends; `run` and `batch`
/// always open their PR, `inject` never does.
fn check_flags(args: &Args) -> Result<(), String> {
    let cve_flags = args.package.is_some() || args.version.is_some() || args.advisory.is_some();
    if cve_flags && args.command != "cve" {
        return Err("--package, --version and --advisory are for `aegis-local cve`".into());
    }
    let eval = args.command == "eval";
    let inject = args.command == "inject";
    if (args.replay && !eval && !inject) || (args.no_pr && !eval) || (args.rescore && !inject) {
        return Err(
            "--replay is for `aegis-local eval` and `aegis-local inject`, --no-pr for `aegis-local eval`, \
                    --rescore for `aegis-local inject`"
                .into(),
        );
    }
    Ok(())
}

async fn main_inner(mut args: Args) -> Result<bool, String> {
    if args.command == "help" {
        banner::print_help();
        return Ok(true);
    }
    if ![
        "run",
        "batch",
        "eval",
        "inject",
        "review",
        "report",
        "ledger",
        "check-repo",
        "cve",
    ]
    .contains(&args.command.as_str())
    {
        return Err(format!("unknown command `{}`", args.command));
    }
    if args.command == "check-repo" {
        let path = args.config.as_deref().ok_or("--config is required")?;
        let opts = check_repo::CheckRepoOptions {
            config_path: path.to_path_buf(),
            no_sandbox: args.no_sandbox,
            skip_baseline_tests: args.skip_tests,
            cancel: cancel_on_ctrl_c(),
        };
        return check_repo::execute_check_repo(&opts).await;
    }
    // Reading and writing the ledger needs neither the model nor the fork.
    if let "review" | "report" | "ledger" = args.command.as_str() {
        let path = args.config.as_deref().ok_or("--config is required")?;
        let config = RunConfig::load(path).map_err(|e| e.to_string())?;
        let text = match (args.command.as_str(), args.action.as_deref()) {
            ("review", _) => {
                let mut review = std::mem::take(&mut args.review);
                review.id = args.id.clone();
                kpi::review(&config, &ledger::open(&config).await?, &review).await?
            }
            ("report", _) => {
                let mut text =
                    kpi::report(&ledger::open(&config).await?, args.set.as_deref()).await?;
                // The jobs are in the database only (#526).
                if args.set.is_none()
                    && config.run.ledger == aegis_lifecycle::LedgerBackend::Postgres
                {
                    let report = ledger::database()
                        .await?
                        .ams_report(None)
                        .await
                        .map_err(|e| e.to_string())?;
                    text.push_str(&kpi::ams(&report));
                }
                text
            }
            ("ledger", Some("import")) => {
                let from = args
                    .from
                    .clone()
                    .unwrap_or_else(|| ledger::json_dir(&config));
                ledger::import(&ledger::database().await?, &from).await?
            }
            ("ledger", Some("export")) => {
                let to = args.to.as_deref().ok_or("--to is required")?;
                ledger::export(&ledger::database().await?, to).await?
            }
            (_, action) => {
                return Err(format!(
                    "`aegis-local ledger` takes import or export, not `{}`",
                    action.unwrap_or_default()
                ));
            }
        };
        println!("{text}");
        return Ok(true);
    }
    check_flags(&args)?;
    let config = args.config.as_deref().ok_or("--config is required")?;
    if args.command == "inject" {
        return run_inject(config, &args).await;
    }
    if args.replay {
        let run = Arc::new(replay_platform(config, !args.no_pr)?);
        return eval(&run, &args, &cancel_on_ctrl_c(), "dry", |run, issue| {
            let replay = Replay::of(issue, &run.config.repo.path).map_err(|e| e.to_string())?;
            run.provider.start(replay);
            Ok(())
        })
        .await;
    }
    let run = Arc::new(platform(config, !args.no_pr).await?);
    banner::print_dashboard(
        &config.display().to_string(),
        &run.config.repo.key,
        &run.config.repo.language.to_string(),
        &run.config.models.core.id,
    );
    let cancel = cancel_on_ctrl_c();
    match args.command.as_str() {
        "run" => {
            let issue = match (&args.issue, &args.issue_file, &args.id) {
                (Some(r), None, None) => fetch(&run, r).await?,
                (None, Some(file), Some(id)) => {
                    IssueInput::from_file(id, file).map_err(|e| e.to_string())?
                }
                _ => return Err("give --issue, or --issue-file with --id".into()),
            };
            let report = one(&run, issue, &cancel).await.map_err(|e| e.to_string())?;
            println!("{}", line(&report));
            Ok(report.pr_url.is_some())
        }
        "cve" => {
            let issue = cve_issue(&args)?;
            let report = one(&run, issue, &cancel).await.map_err(|e| e.to_string())?;
            println!("{}", line(&report));
            Ok(report.pr_url.is_some())
        }
        "batch" => {
            let list = args.issues.as_deref().ok_or("--issues is required")?;
            let text = std::fs::read_to_string(list)
                .map_err(|e| format!("cannot read {}: {e}", list.display()))?;
            let mut all_ok = true;
            for entry in text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                if cancel.is_cancelled() {
                    println!("{entry}\tskipped\tcancelled");
                    all_ok = false;
                    continue;
                }
                let result = match fetch(&run, entry).await {
                    Ok(issue) => one(&run, issue, &cancel).await.map_err(|e| e.to_string()),
                    Err(e) => Err(e),
                };
                match result {
                    Ok(report) => {
                        all_ok &= report.pr_url.is_some();
                        println!("{}", line(&report));
                    }
                    Err(e) => {
                        all_ok = false;
                        println!("{entry}\terror\t{e}");
                    }
                }
            }
            Ok(all_ok)
        }
        "eval" => eval(&run, &args, &cancel, "r", |_, _| Ok(())).await,
        other => Err(format!("unknown command `{other}`")),
    }
}

/// `aegis-local inject`, with the model or replayed, and no PR either way.
async fn run_inject(config: &Path, args: &Args) -> Result<bool, String> {
    let set = args.set.as_deref().ok_or("--set is required")?;
    if args.rescore {
        let cfg = RunConfig::load(config).map_err(|e| e.to_string())?;
        if args.replay {
            let store = JsonFileLedger::new(cfg.run.state_dir.join("ledger-replay"));
            return inject::rescore(&cfg, &store, set, &args.only, "dry").await;
        }
        let store = ledger::open(&cfg).await?;
        return inject::rescore(&cfg, &store, set, &args.only, "r").await;
    }
    let cancel = cancel_on_ctrl_c();
    if args.replay {
        let run = Arc::new(replay_platform(config, false)?);
        return inject::inject(&run, set, &args.only, &cancel, "dry", |run, issue| {
            let replay = Replay::of(issue, &run.config.repo.path).map_err(|e| e.to_string())?;
            run.provider.start(replay);
            Ok(())
        })
        .await;
    }
    let run = Arc::new(platform(config, false).await?);
    inject::inject(&run, set, &args.only, &cancel, "r", |_, _| Ok(())).await
}

/// Runs the set's issues of the configured repo's language, one after the
/// other, each under a new run id. Exit code 0 when every run opened a PR
/// whose hidden tests pass.
async fn eval<P, S>(
    run: &Arc<Platform<P, S>>,
    args: &Args,
    cancel: &CancellationToken,
    mark: &str,
    before: impl Fn(&Platform<P, S>, &EvalIssue) -> Result<(), String>,
) -> Result<bool, String>
where
    P: ModelProvider + Send + Sync + 'static,
    S: LedgerStore + Send + Sync + 'static,
{
    let dir = args.set.as_deref().ok_or("--set is required")?;
    let set = aegis_lifecycle::load_set(dir).map_err(|e| e.to_string())?;
    let language = run.config.repo.language;
    let picked: Vec<_> = set
        .iter()
        .filter(|i| i.language == language)
        .filter(|i| args.only.is_empty() || args.only.contains(&i.id))
        .collect();
    if picked.is_empty() {
        return Err(format!("no {language} issue in {} matches", dir.display()));
    }
    aegis_lifecycle::check_set(&picked, &run.config)?;
    let (mut prs, mut hidden_ok) = (0, 0);
    for issue in &picked {
        if cancel.is_cancelled() {
            println!("{}\tskipped\tcancelled", issue.id);
            continue;
        }
        let run_id = aegis_lifecycle::next_run_id(&run.store, &issue.id, mark)
            .await
            .map_err(|e| e.to_string())?;
        let job = issue.job(&run.config, &run_id).map_err(|e| e.to_string())?;
        if let Err(e) = before(run, issue) {
            println!("{run_id}\terror\t{e}");
            continue;
        }
        match one(run, job, cancel).await {
            Ok(report) => {
                // Dry runs without PRs end at the same point.
                prs += usize::from(report.outcome == Outcome::PrOpened);
                hidden_ok += usize::from(report.hidden_tests_passed == Some(true));
                println!("{}", line(&report));
            }
            Err(e) => println!("{run_id}\terror\t{e}"),
        }
    }
    println!(
        "{} issues: {prs} passed the gate, {hidden_ok} with hidden tests passing",
        picked.len()
    );
    Ok(hidden_ok == picked.len())
}

#[tokio::main]
async fn main() -> ExitCode {
    // What a killed run of an earlier process left on the daemon goes at
    // this process's first use of it (#873).
    aegis_gate::sweep_orphans_on_first_use();
    let mut raw_args = std::env::args().skip(1).peekable();
    if raw_args.peek().is_none() {
        banner::print_help();
        return ExitCode::SUCCESS;
    }
    let args = match parse_args(raw_args) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("aegis-local: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match main_inner(args).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("aegis-local: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_refs_and_arguments() {
        assert_eq!(
            parse_issue_ref("scrapy/scrapy#6123").unwrap(),
            ("scrapy".into(), "scrapy".into(), 6123)
        );
        for bad in ["scrapy#1", "a/b#x", "/b#1", "a/b"] {
            assert!(parse_issue_ref(bad).is_err(), "{bad}");
        }
        let args = parse_args(
            ["run", "--config", "c.toml", "--issue", "a/b#1"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        assert_eq!(args.command, "run");
        assert_eq!(args.issue.as_deref(), Some("a/b#1"));
        assert!(parse_args(["run", "--bogus"].into_iter().map(String::from)).is_err());

        let args = parse_args(
            ["ledger", "export", "--config", "c.toml", "--to", "out"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        assert_eq!(
            (args.command.as_str(), args.action.as_deref()),
            ("ledger", Some("export"))
        );
        assert_eq!(args.to.as_deref(), Some(Path::new("out")));
        assert!(parse_args(["ledger"].into_iter().map(String::from)).is_err());
    }

    #[test]
    fn a_cve_job_comes_from_its_flags_checked() {
        let args = |argv: &[&str]| parse_args(argv.iter().map(|s| s.to_string())).unwrap();
        let issue = cve_issue(&args(&[
            "cve",
            "--package",
            "@scope/left-pad",
            "--version",
            "1.0.1",
            "--advisory",
            "GHSA-abcd-efgh-ijkl",
        ]))
        .unwrap();
        assert_eq!(issue.id, "cve-scope-left-pad-1.0.1");
        assert_eq!(
            issue.url,
            "https://osv.dev/vulnerability/GHSA-abcd-efgh-ijkl"
        );
        assert_eq!(
            issue.title,
            "Raise @scope/left-pad to 1.0.1 (GHSA-abcd-efgh-ijkl)"
        );
        assert_eq!(issue.cve.unwrap().version, "1.0.1");
        let named = cve_issue(&args(&[
            "cve",
            "--package",
            "x",
            "--version",
            "1",
            "--advisory",
            "CVE-1-2",
            "--id",
            "mine",
        ]))
        .unwrap();
        assert_eq!(named.id, "mine");
        // Missing and unsafe values, and the flags on another command.
        let missing = cve_issue(&args(&["cve", "--package", "x", "--version", "1"])).unwrap_err();
        assert!(missing.contains("--advisory is required"), "{missing}");
        let flag = cve_issue(&args(&[
            "cve",
            "--package",
            "--precise",
            "--version",
            "1",
            "--advisory",
            "A-1",
        ]))
        .unwrap_err();
        assert!(flag.contains("not a plain package name"), "{flag}");
        assert!(check_flags(&args(&["run", "--package", "x"])).is_err());
        assert!(check_flags(&args(&["cve", "--package", "x"])).is_ok());
    }

    #[test]
    fn no_pr_is_for_eval_with_or_without_replay() {
        let check =
            |argv: &[&str]| check_flags(&parse_args(argv.iter().map(|s| s.to_string())).unwrap());
        assert!(check(&["eval", "--no-pr"]).is_ok());
        assert!(check(&["eval", "--replay"]).is_ok());
        assert!(check(&["eval", "--replay", "--no-pr"]).is_ok());
        assert!(check(&["eval"]).is_ok());
        // `inject` replays but never opens a PR, so `--no-pr` says nothing.
        assert!(check(&["inject", "--replay"]).is_ok());
        assert!(check(&["inject", "--rescore"]).is_ok());
        assert!(check(&["eval", "--rescore"]).is_err());
        for bad in [
            ["run", "--no-pr"],
            ["batch", "--replay"],
            ["inject", "--no-pr"],
        ] {
            assert!(check(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_missing_aci_stops_the_command_before_the_ledger() {
        let state = std::env::temp_dir().join(format!("aegis-no-aci-{}", std::process::id()));
        let poc = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/poc.toml");
        let mut config = RunConfig::load(&poc).unwrap();
        config.run.state_dir = state.clone();
        config.run.pricing =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/pricing.toml");
        let missing = state.join("no-such-aegis-aci");
        config.run.aci_bin = Some(missing.clone());
        let store = JsonFileLedger::new(state.join("ledger"));
        let err = finish_platform(
            config.clone(),
            ReplayProvider::default(),
            store,
            aegis_pr::TokenSource::Static(String::new()),
        )
        .err()
        .unwrap();
        assert!(err.contains(&missing.display().to_string()), "{err}");
        assert!(err.contains("`run.aci_bin`"), "{err}");
        assert!(err.contains("cargo build -p aegis-aci"), "{err}");
        assert!(!state.exists());

        // Any file will do: the check only looks for it.
        config.run.aci_bin = Some(std::env::current_exe().unwrap());
        assert!(config.check_aci_bin().is_ok());
    }

    /// #643: `aegis run` takes a service principal's client secret and
    /// sends its tokens, as the server does.
    #[tokio::test]
    async fn a_run_on_an_azure_fork_takes_a_service_principal() {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/contoso/oauth2/v2.0/token"))
            .and(body_string_contains("client_secret=s3cret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "token_type": "Bearer", "expires_in": 3599, "access_token": "eyJh.eyJ1.c2ln"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let poc = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/poc.toml");
        let mut config = RunConfig::load(&poc).unwrap();
        config.run.open_prs = true;
        let fork = &mut config.repo.fork;
        fork.platform = aegis_lifecycle::ForkPlatform::AzureDevOps;
        fork.api = "https://dev.azure.com/acme".into();
        fork.owner = "Shop".into();
        fork.name = "cart".into();
        fork.token_env = format!("AEGIS_TEST_ENTRA_SECRET_{}", std::process::id());
        fork.entra = Some(aegis_lifecycle::EntraConfig {
            tenant: "contoso".into(),
            client_id: "app-1".into(),
            authority: server.uri(),
        });
        let err = fork_token(&config).unwrap_err();
        assert!(err.contains("client secret"), "{err}");
        // SAFETY: the variable is this test's own, named by its process.
        unsafe { std::env::set_var(&config.repo.fork.token_env, "s3cret") };
        let source = fork_token(&config).unwrap();
        assert!(matches!(source, aegis_pr::TokenSource::Entra(_)));
        let forge = aegis_lifecycle::fork_forge_of(&config.repo.fork, &source).unwrap();
        let remote = forge.remote_now().await.unwrap();
        assert_eq!(remote.credentials().unwrap().1, "eyJh.eyJ1.c2ln");
        assert_eq!(source.token().await.unwrap(), "eyJh.eyJ1.c2ln");
        unsafe { std::env::remove_var(&config.repo.fork.token_env) };
    }

    #[test]
    fn the_poc_config_loads() {
        let config =
            RunConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/poc.toml"))
                .unwrap();
        assert_eq!(config.repo.key, "scrapy");
        assert_eq!(config.models.core.id, "claude-sonnet-5-5");
        assert_eq!(config.run.ledger, aegis_lifecycle::LedgerBackend::Json);
        let profile = Profiles::builtin()
            .unwrap()
            .get(config.repo.language)
            .unwrap()
            .resolve(&config.repo.profile_overrides().unwrap())
            .unwrap();
        assert!(profile.gate.test.argv().contains(&"-n".to_owned()));
    }

    #[test]
    fn the_typst_config_loads() {
        let config =
            RunConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/typst.toml"))
                .unwrap();
        assert_eq!(config.repo.key, "typst");
        assert_eq!(config.run.sandbox_env["CARGO_BUILD_JOBS"], "2");
        let profile = Profiles::builtin()
            .unwrap()
            .get(config.repo.language)
            .unwrap()
            .resolve(&config.repo.profile_overrides().unwrap())
            .unwrap();
        assert!(profile.fetch_hosts.contains(&"github.com".to_owned()));
        assert_eq!(
            profile.edit_format.command().unwrap().argv()[..3],
            ["rustfmt", "--edition", "2024"]
        );
        assert!(profile.edit_stdin);
        assert!(profile.gate.harness.is_some());
    }
}

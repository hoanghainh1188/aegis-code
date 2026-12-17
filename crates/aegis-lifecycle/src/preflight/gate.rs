//! The baseline gate of the pre-flight check: the repo's own gate on its
//! base, with no patch.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use aegis_gate::{
    AuditPolicy, BuildCache, CancelToken, FetchStep, GateReport, GateRequest, Sandbox, ScopePolicy,
    SecretPolicy, Sidecars, StepName, StepReport, StepStatus, run_gate,
};
use aegis_lang::RepoProfiles;
use tokio_util::sync::CancellationToken;

use super::{CheckItem, CheckStatus, PreflightReport};
use crate::RunConfig;
use crate::run::{AbortOnDrop, CancelOnDrop};

/// A baseline gate slower than this passes with a warning: a pilot's jobs
/// run it again for every patch (#874).
pub(super) const SLOW_BASELINE: Duration = Duration::from_secs(600);

/// The repo's gate on its base, into `report`: its steps, whether its tests
/// could reach what they need, and how long it took. `cancel` stops it.
pub(super) async fn run_baseline_gate(
    cfg: &RunConfig,
    profiles: &RepoProfiles,
    use_sandbox: bool,
    fetch: bool,
    cancel: &CancellationToken,
    report: &mut PreflightReport,
) {
    // One per repo: repos of a tenant share its state dir.
    let work_dir = cfg
        .run
        .state_dir
        .join("preflight-check")
        .join(&cfg.repo.key);
    let inputs = match prepare(cfg, profiles, use_sandbox, fetch, &work_dir).await {
        Ok(inputs) => inputs,
        Err(why) => {
            report.add(failed("Baseline Execution", why));
            return;
        }
    };
    let declared: Vec<String> = cfg.repo.sidecars.iter().map(|s| s.name.clone()).collect();
    let started = Instant::now();
    match run(cfg, profiles, inputs, &work_dir, cancel).await {
        Ok(gate) => {
            let elapsed = started.elapsed();
            add_results(report, &gate, elapsed, &declared);
            let limit = Duration::from_secs(cfg.run.step_timeout_s);
            report.add(sla_item(elapsed, limit));
        }
        Err(e) => report.add(failed(
            "Baseline Gate",
            format!("Gate execution error: {e}"),
        )),
    }
    if let Err(e) = tokio::fs::remove_dir_all(&work_dir).await {
        tracing::warn!(dir = %work_dir.display(), error = %e, "removing the pre-flight gate's directory");
    }
}

/// What the gate runs with, as a job's gate would (#874): the job's
/// sandbox (its caches, an OpenTofu stack's providers), and with `fetch`
/// its fetch step and build cache (#599).
struct Inputs {
    sandbox: Option<Sandbox>,
    fetch: Option<FetchStep>,
    build_cache: Option<BuildCache>,
    sidecars: Option<Sidecars>,
    env: Vec<(String, String)>,
}

async fn prepare(
    cfg: &RunConfig,
    profiles: &RepoProfiles,
    use_sandbox: bool,
    fetch: bool,
    work_dir: &Path,
) -> Result<Inputs, String> {
    // A directory a gone check left behind may be there.
    let _ = tokio::fs::remove_dir_all(work_dir).await;
    tokio::fs::create_dir_all(work_dir)
        .await
        .map_err(|e| format!("Failed to create gate working directory: {e}"))?;
    let part = &profiles.parts()[0];
    let sandbox = match use_sandbox {
        true => crate::run::gate_sandbox(cfg, part)
            .map_err(|e| format!("The sandbox cannot be set up: {e}"))?,
        false => None,
    };
    let (fetch, build_cache) = match (sandbox.is_some(), fetch) {
        (true, true) => (
            crate::run::gate_fetch(cfg, profiles.root()),
            crate::run::gate_build_cache(cfg, part),
        ),
        _ => (None, None),
    };
    // Sidecars run beside a sandbox only.
    let sidecars = sandbox
        .is_some()
        .then(|| cfg.repo.gate_sidecars(&cfg.run))
        .flatten();
    // On the machine, an OpenTofu stack's providers (#760).
    let env = crate::run::tofu_machine_env(cfg, profiles.parts().iter().map(|p| &p.profile))
        .map_err(|e| format!("OpenTofu's providers cannot be set up: {e}"))?;
    Ok(Inputs {
        sandbox,
        fetch,
        build_cache,
        sidecars,
        env,
    })
}

/// Runs the gate on the base in `work_dir`; `cancel` stops it, as does
/// dropping this future.
async fn run(
    cfg: &RunConfig,
    profiles: &RepoProfiles,
    inputs: Inputs,
    work_dir: &Path,
    cancel: &CancellationToken,
) -> Result<GateReport, String> {
    let gate_cancel = CancelToken::new();
    let _stop = CancelOnDrop(gate_cancel.clone());
    let _watcher = AbortOnDrop(tokio::spawn({
        let (outer, inner) = (cancel.clone(), gate_cancel.clone());
        async move {
            outer.cancelled().await;
            inner.cancel();
        }
    }));
    let repo = cfg.repo.path.clone();
    let base = cfg.repo.base.clone();
    let profile = profiles.root().clone();
    let tofu_state = cfg.repo.tofu_state.clone();
    let work_dir = work_dir.to_path_buf();
    let step_timeout = Duration::from_secs(cfg.run.step_timeout_s);
    tokio::task::spawn_blocking(move || {
        run_gate(&GateRequest {
            tofu_state: tofu_state.as_deref(),
            repo: &repo,
            base: &base,
            profile: &profile,
            allowed: &BTreeSet::new(),
            repro: None,
            work_dir: &work_dir,
            env: inputs.env,
            step_timeout,
            cancel: gate_cancel,
            sandbox: inputs.sandbox,
            fetch: inputs.fetch,
            build_cache: inputs.build_cache,
            allowed_tests: vec![],
            reference_groups: vec![],
            sonar: None,
            audit: AuditPolicy::default(),
            scope: ScopePolicy::default(),
            secrets: SecretPolicy::default(),
            parts: vec![],
            sidecars: inputs.sidecars,
            dependency_policy: aegis_gate::DependencyPolicy::Locked,
            test_mode: aegis_gate::TestMode::Reproduce,
        })
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
    .map_err(|e| format!("Gate error: {e}"))
}

/// The style steps, the tests, and whether they could reach what they need.
fn add_results(
    report: &mut PreflightReport,
    gate: &GateReport,
    elapsed: Duration,
    declared: &[String],
) {
    for step in &gate.steps {
        match step.name {
            StepName::Format => report.add(style_item("Baseline Format", step)),
            StepName::Lint => report.add(style_item("Baseline Lint", step)),
            _ => {}
        }
    }
    let test = gate.steps.iter().find(|s| s.name == StepName::Test);
    report.add(test_item(test, elapsed));
    report.add(isolation_item(test, declared));
}

/// Tests that failed on what looks like a blocked connection.
fn isolation_item(test: Option<&StepReport>, declared: &[String]) -> CheckItem {
    let blocked = test
        .filter(|t| t.status != StepStatus::Passed || t.fails_on_base)
        .is_some_and(|t| {
            t.logs
                .iter()
                .any(|log| std::fs::read_to_string(log).is_ok_and(|c| scan_for_network_issues(&c)))
        });
    let (status, detail) = match blocked {
        true => (CheckStatus::Fail, network_hint(declared)),
        false => (
            CheckStatus::Pass,
            "Zero blocked network/database connections detected in air-gapped sandbox".into(),
        ),
    };
    CheckItem {
        category: "Isolation",
        name: "Network & DB Isolation".into(),
        status,
        detail,
        is_blocking: blocked,
    }
}

/// How long the baseline took: over the step timeout blocks, over
/// [`SLOW_BASELINE`] warns.
fn sla_item(elapsed: Duration, limit: Duration) -> CheckItem {
    let took = elapsed.as_secs_f64();
    let (status, detail, is_blocking) = if elapsed > limit {
        (
            CheckStatus::Fail,
            format!(
                "Baseline gate took {took:.1}s, exceeding SLA timeout of {:.1}s",
                limit.as_secs_f64()
            ),
            true,
        )
    } else if elapsed > SLOW_BASELINE {
        (
            CheckStatus::Warn,
            format!(
                "Baseline gate took {took:.1}s (> {} minutes); consider optimizing tests for pilot",
                SLOW_BASELINE.as_secs() / 60
            ),
            false,
        )
    } else {
        (
            CheckStatus::Pass,
            format!("Total execution time {took:.1}s satisfies SLA"),
            false,
        )
    };
    CheckItem {
        category: "SLA",
        name: "Execution Duration".into(),
        status,
        detail,
        is_blocking,
    }
}

/// A blocking failure of the gate's category.
fn failed(name: &str, detail: String) -> CheckItem {
    CheckItem {
        category: "Gate",
        name: name.into(),
        status: CheckStatus::Fail,
        detail,
        is_blocking: true,
    }
}

/// The first lines of a step's detail, on one line.
fn summary(detail: &str) -> String {
    detail
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Format or lint on the base. The gate judges a patch by the findings it
/// adds, so a base that fails is a warning, not a blocker; but it is not a
/// pass either, though the gate says passed (#487).
fn style_item(name: &str, step: &StepReport) -> CheckItem {
    let took = step.duration.as_secs_f64();
    let (status, detail) = match &step.status {
        StepStatus::Passed if step.fails_on_base => (
            CheckStatus::Warn,
            format!(
                "Fails on the base branch ({took:.1}s); patches are judged by the findings they add"
            ),
        ),
        StepStatus::Passed => (CheckStatus::Pass, format!("Passed ({took:.1}s)")),
        StepStatus::Skipped(why) => (CheckStatus::Skip, format!("Skipped: {why:?}")),
        StepStatus::Failed => (
            CheckStatus::Warn,
            format!("Failed ({took:.1}s): {}", summary(&step.detail)),
        ),
    };
    CheckItem {
        category: "Gate",
        name: name.into(),
        status,
        detail,
        is_blocking: false,
    }
}

/// The test suite on the base: it must pass there. A suite the gate lets
/// through because the base fails the same tests fails here (#487): every
/// patch would start from failing tests.
fn test_item(test: Option<&StepReport>, elapsed: Duration) -> CheckItem {
    let (status, detail) = match test {
        None => (CheckStatus::Fail, "The gate ran no test step".to_owned()),
        Some(t) if t.status == StepStatus::Passed && !t.fails_on_base => (
            CheckStatus::Pass,
            format!("Test suite passed cleanly in {:.1}s", elapsed.as_secs_f64()),
        ),
        Some(t) if t.status == StepStatus::Passed => (
            CheckStatus::Fail,
            format!("Tests fail on the base branch: {}", summary(&t.detail)),
        ),
        Some(StepReport {
            status: StepStatus::Skipped(why),
            ..
        }) => (
            CheckStatus::Fail,
            format!("The test step did not run: {why:?}"),
        ),
        Some(t) => (
            CheckStatus::Fail,
            format!("Baseline tests failed: {}", summary(&t.detail)),
        ),
    };
    CheckItem {
        category: "Gate",
        name: "Baseline Unit Tests".into(),
        status,
        detail,
        is_blocking: true,
    }
}

/// What to do about tests that could not connect: declare the services
/// they need, or check the ones declared (#490).
fn network_hint(declared: &[String]) -> String {
    if declared.is_empty() {
        "Tests could not connect to a service (PostgreSQL/Redis/MySQL or the network). \
         Declare the services they need as `[[repo.sidecars]]` (docs/runbook/repos.md)"
            .into()
    } else {
        format!(
            "Tests could not connect to a service, with sidecars {} declared. Check their \
             `test_env` and host names, or `localhost = true` for tests that use localhost",
            declared.join(", ")
        )
    }
}

/// Scans test failure output for signatures of network or database access attempts blocked by `--network none`.
fn scan_for_network_issues(content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    let signatures = [
        "connection refused",
        "econnrefused",
        "dial tcp",
        "127.0.0.1:5432",
        "localhost:5432",
        "127.0.0.1:3306",
        "localhost:3306",
        "127.0.0.1:6379",
        "localhost:6379",
        "network is unreachable",
        "failed to connect to",
        "could not connect to server",
        "name or service not known",
        "getaddrinfo",
    ];
    signatures.iter().any(|&sig| lower.contains(sig))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use super::super::{PreflightOptions, run_preflight};
    use super::*;

    #[test]
    fn test_scan_for_network_issues() {
        assert!(scan_for_network_issues(
            "Error: connect ECONNREFUSED 127.0.0.1:5432"
        ));
        assert!(scan_for_network_issues(
            "dial tcp 127.0.0.1:6379: connect: connection refused"
        ));
        assert!(scan_for_network_issues(
            "Fatal error: Could not connect to server at localhost:5432"
        ));
        assert!(scan_for_network_issues("Failed to connect to redis"));
        assert!(!scan_for_network_issues(
            "assertion `left == right` failed: expected 42, got 0"
        ));
        assert!(!scan_for_network_issues("test my_func ... ok"));
    }

    /// A docker for the Python profile's gate: the daemon answers, the
    /// image is there, `ruff check` runs `lint` and `pytest` runs `test`
    /// (shell), anything else passes. `run` is what `docker run` does
    /// before the command; `started` is the container's start time.
    #[cfg(unix)]
    fn gate_docker(dir: &Path, run: &str, started: &str, lint: &str, test: &str) -> String {
        let path = dir.join("docker");
        let script = format!(
            "#!/bin/sh\n\
             case \"$1\" in\n\
             version|info) echo 29.0.1; exit 0;;\n\
             image|rm) exit 0;;\n\
             inspect) case \"$3\" in *StartedAt*) {started};; *) echo false;; esac; exit 0;;\n\
             esac\n\
             {run}\n\
             case \"$*\" in\n\
             *'ruff check'*) {lint};;\n\
             *pytest*) {test};;\n\
             esac\n\
             exit 0\n"
        );
        crate::exec_script::write_executable(&path, &script);
        path.display().to_string()
    }

    /// A Python repo on `main` and a configuration that checks it with
    /// `docker` in place of Docker.
    #[cfg(unix)]
    fn python_repo(dir: &Path, docker: &str) -> PathBuf {
        let files = [
            ("calc.py", "def add(a, b):\n    return a + b\n"),
            (
                "tests/test_calc.py",
                "from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n",
            ),
            ("requirements.txt", "pytest\n"),
        ];
        repo_with(dir, docker, "python", &files, "")
    }

    /// A repo of `language` with `files` on `main`, and a configuration
    /// that checks it with `docker` in place of Docker; `more` is added to
    /// the configuration.
    #[cfg(unix)]
    fn repo_with(
        dir: &Path,
        docker: &str,
        language: &str,
        files: &[(&str, &str)],
        more: &str,
    ) -> PathBuf {
        let repo = dir.join("repo");
        for (name, text) in files {
            let path = repo.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        let pricing = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/pricing.toml");
        let config = dir.join("check.toml");
        std::fs::write(
            &config,
            format!(
                r#"[provider]
kind = "claude_api"
api_key_env = "ANTHROPIC_API_KEY"
[models.light]
id = "claude-haiku-5-5"
[models.core]
id = "claude-sonnet-5-5"
[models.expert]
id = "claude-opus-5-5"
[run]
state_dir = "{state}"
pricing = "{pricing}"
step_timeout_s = 60
sandbox = true
docker = "{docker}"
[budget]
max_cost_usd = 1.0
[repo]
path = "{repo}"
language = "{language}"
base = "main"
key = "calc"
[repo.fork]
owner = "bot"
name = "calc"
token_env = "UNUSED"
[identity]
name = "aegis-bot"
email = "aegis-bot@users.noreply.github.com"
{more}
"#,
                state = dir.join("state").display(),
                pricing = pricing.display(),
                repo = repo.display(),
            ),
        )
        .unwrap();
        config
    }

    /// The report of `check-repo` on the Python repo with a docker
    /// built by [`gate_docker`].
    #[cfg(unix)]
    async fn check_with(
        name: &str,
        run: &str,
        started: &str,
        lint: &str,
        test: &str,
    ) -> PreflightReport {
        let dir = std::env::temp_dir().join(format!("aegis-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let docker = gate_docker(&dir, run, started, lint, test);
        let config_path = python_repo(&dir, &docker);
        let cfg = RunConfig::load(&config_path).unwrap();
        let mut report = PreflightReport::default();
        run_preflight(&cfg, &PreflightOptions::default(), &mut report).await;
        let _ = std::fs::remove_dir_all(&dir);
        report
    }

    fn item<'a>(report: &'a PreflightReport, name: &str) -> &'a CheckItem {
        report
            .items
            .iter()
            .find(|i| i.name == name)
            .unwrap_or_else(|| panic!("no item {name}: {report:#?}"))
    }

    const STARTED: &str = "echo 2026-11-14T09:00:00.1Z";
    const PASSES: &str = "exit 0";
    const FAILING_TEST: &str =
        "echo 'FAILED tests/test_calc.py::test_add - assert 3 == 4'; echo '1 failed'; exit 1";

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_repo_whose_gate_passes_is_ready() {
        let report = check_with("ready", "", STARTED, PASSES, PASSES).await;
        assert!(!report.has_blocking_failures(), "{report:#?}");
        assert_eq!(
            item(&report, "Baseline Unit Tests").status,
            CheckStatus::Pass
        );
        assert_eq!(item(&report, "Baseline Lint").status, CheckStatus::Pass);
    }

    /// #487: the gate lets a failure the base has through; on the base
    /// itself, that is the failure.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn tests_that_fail_on_the_base_block() {
        let report = check_with("failing-tests", "", STARTED, PASSES, FAILING_TEST).await;
        let tests = item(&report, "Baseline Unit Tests");
        assert_eq!(tests.status, CheckStatus::Fail, "{report:#?}");
        assert!(tests.detail.contains("test_add"), "{tests:?}");
        assert!(report.has_blocking_failures());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_lint_that_fails_on_the_base_is_a_warning() {
        let report = check_with("failing-lint", "", STARTED, "echo 'E501 x'; exit 1", PASSES).await;
        let lint = item(&report, "Baseline Lint");
        assert_eq!(lint.status, CheckStatus::Warn, "{report:#?}");
        assert!(!report.has_blocking_failures(), "{report:#?}");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn containers_that_never_start_block() {
        let refused = "echo 'docker: Error response from daemon: refused' >&2; exit 125";
        let report = check_with("refused", refused, "exit 1", PASSES, PASSES).await;
        let gate = item(&report, "Baseline Gate");
        assert_eq!(gate.status, CheckStatus::Fail, "{report:#?}");
        assert!(gate.detail.contains("did not start"), "{gate:?}");
        assert!(report.has_blocking_failures());
    }

    /// #874: with fetch off, the baseline gate of an OpenTofu stack runs
    /// in the job's sandbox, with the deployment's providers mounted, as
    /// the job's gate does.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stack_s_baseline_gets_the_providers_without_fetch() {
        let dir = std::env::temp_dir().join(format!("aegis-check-tofu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mirror = dir.join("mirror");
        std::fs::create_dir_all(&mirror).unwrap();
        let calls = dir.join("calls");
        let docker = dir.join("docker");
        crate::exec_script::write_executable(
            &docker,
            &format!(
                "#!/bin/sh\n\
                 echo \"$*\" >> '{}'\n\
                 case \"$1\" in\n\
                 version|info) echo 29.0.1;;\n\
                 inspect) case \"$3\" in *StartedAt*) {STARTED};; *) echo false;; esac;;\n\
                 esac\n\
                 exit 0\n",
                calls.display()
            ),
        );
        let files = [
            ("main.tf", "resource \"null_resource\" \"x\" {}\n"),
            (".terraform.lock.hcl", "# providers\n"),
        ];
        let more = format!("[run.tofu]\nmirror = \"{}\"\n", mirror.display());
        let config = repo_with(
            &dir,
            &docker.display().to_string(),
            "opentofu",
            &files,
            &more,
        );
        let cfg = RunConfig::load(&config).unwrap();
        let mut report = PreflightReport::default();
        run_preflight(&cfg, &PreflightOptions::default(), &mut report).await;

        let calls = std::fs::read_to_string(&calls).unwrap();
        let runs: Vec<&str> = calls.lines().filter(|l| l.starts_with("run ")).collect();
        assert!(!runs.is_empty(), "no container ran: {report:#?}\n{calls}");
        for run in runs {
            assert!(
                run.contains("TF_CLI_CONFIG_FILE=/aegis-tofu/tofurc"),
                "{run}"
            );
            assert!(
                run.contains(&format!("{}:{}", mirror.display(), mirror.display())),
                "{run}"
            );
        }
        assert!(
            !cfg.run
                .state_dir
                .join("preflight-check")
                .join(&cfg.repo.key)
                .exists(),
            "the gate's directory is removed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

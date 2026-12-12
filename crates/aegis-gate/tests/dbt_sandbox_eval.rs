//! `tests/fixtures/dbt-shop` through the gate in its Docker sandbox (#764,
//! ADR 0022 Decision 6): dbt from the `aegis-sandbox-dbt` image, the gate's
//! own offline `profiles.yml`, once on DuckDB and once on a PostgreSQL
//! sidecar (ADR 0013). Skips without Docker or the images, unless
//! `AEGIS_REQUIRE_DOCKER=1`:
//!
//! ```sh
//! docker build -t aegis-sandbox-python docker/python
//! docker build -t aegis-sandbox-dbt docker/dbt
//! docker pull postgres:16-alpine
//! cargo test -p aegis-gate --test it -- dbt_sandbox_eval:: --nocapture --test-threads=1
//! ```
//!
//! The packages cases (#777) also need the network: `dbt deps` reaches the
//! dbt Hub through the egress proxy, which runs in `aegis-sandbox-python`.
#![cfg(unix)]

use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use aegis_gate::{
    AuditPolicy, CancelToken, Egress, FetchStep, GateReport, GateRequest, Hardening, Limits,
    Sandbox, SidecarSpec, Sidecars, StepName, StepStatus, run_gate,
};
use aegis_lang::{Language, ResolvedProfile};
use common::{Repo, profile};

const IMAGE: &str = "aegis-sandbox-dbt";
/// The egress proxy's image, as in `egress.rs`.
const PROXY: &str = "aegis-sandbox-python";
const POSTGRES: &str = "postgres:16-alpine";
/// Where the gate's DuckDB profile builds, in the project's `target/`.
const DUCKDB_FILE: &str = "target/aegis_ci.duckdb";

/// The repo's commands carry no `--profiles-dir`: dbt reads the gate's
/// `DBT_PROFILES_DIR`, never the repo's `profiles.yml`.
fn dbt_profile(target: &str) -> ResolvedProfile {
    profile(Language::Python, &dbt_profile_toml(target))
}

fn dbt_profile_toml(target: &str) -> String {
    format!(
        r#"
image = "{IMAGE}"
fetch = false
audit = false

[gate]
format = false
lint = ["dbt", "parse", "--no-use-colors"]
test = ["dbt", "build", "--no-use-colors"]
test_output = "dbt"
repro_test = [
  "dbt", "build", "--no-use-colors",
  "--indirect-selection", "cautious", "--select", "{{test}}",
]
repro_ran = 'Done\. PASS='
coverage = false
dbt_target = "{target}"
"#
    )
}

fn docker_ready(images: &[&str]) -> bool {
    let ok = images.iter().all(|image| {
        Command::new("docker")
            .args(["image", "inspect", image])
            .output()
            .is_ok_and(|o| o.status.success())
    });
    if !ok {
        assert!(
            std::env::var("AEGIS_REQUIRE_DOCKER").as_deref() != Ok("1"),
            "docker or one of {images:?} is missing"
        );
        eprintln!("skipping: docker or one of {images:?} is missing");
    }
    ok
}

fn sandbox(prof: &ResolvedProfile) -> Sandbox {
    sandbox_with(prof, vec![])
}

fn sandbox_with(prof: &ResolvedProfile, mounts: Vec<(PathBuf, String)>) -> Sandbox {
    Sandbox {
        docker: "docker".into(),
        image: prof.image.clone(),
        mounts,
        env: vec![],
        network: None,
        read_only_mounts: true,
        fixed_mounts: vec![],
        hardening: Hardening::new(Limits::default(), &prof.profile.sandbox),
    }
}

/// The sidecar a dbt-on-PostgreSQL repo declares: its `test_env` is what
/// the gate's profile reads.
fn postgres() -> SidecarSpec {
    SidecarSpec {
        name: "postgres".into(),
        image: POSTGRES.into(),
        user: "70:70".into(),
        env: BTreeMap::from([
            ("POSTGRES_DB".into(), "shop".into()),
            ("POSTGRES_HOST_AUTH_METHOD".into(), "trust".into()),
        ]),
        tmpfs: vec![
            "/var/lib/postgresql/data".into(),
            "/var/run/postgresql".into(),
        ],
        ready: ["pg_isready", "-h", "localhost", "-U", "postgres"]
            .map(str::to_owned)
            .to_vec(),
        ready_timeout_s: 30,
        localhost: false,
        test_env: BTreeMap::from([
            ("PGHOST".into(), "postgres".into()),
            ("PGPORT".into(), "5432".into()),
            ("PGUSER".into(), "postgres".into()),
            ("PGDATABASE".into(), "shop".into()),
        ]),
        memory_mb: Some(512),
        cpus: Some(1),
    }
}

fn gate(repo: &Repo, prof: &ResolvedProfile, sidecars: Option<SidecarSpec>) -> GateReport {
    gate_in(repo, prof, sidecars, sandbox(prof), None)
}

fn gate_in(
    repo: &Repo,
    prof: &ResolvedProfile,
    sidecars: Option<SidecarSpec>,
    sandbox: Sandbox,
    fetch: Option<FetchStep>,
) -> GateReport {
    let allowed = BTreeSet::new();
    let (dir, work) = (repo.dir(), repo.work());
    run_gate(&GateRequest {
        tofu_state: None,
        repo: &dir,
        base: "main",
        profile: prof,
        allowed: &allowed,
        repro: None,
        work_dir: &work,
        env: vec![],
        step_timeout: Duration::from_secs(300),
        cancel: CancelToken::new(),
        sandbox: Some(sandbox),
        fetch,
        build_cache: None,
        allowed_tests: vec![],
        reference_groups: vec![],
        sonar: None,
        audit: AuditPolicy::default(),
        scope: aegis_gate::ScopePolicy::default(),
        secrets: aegis_gate::SecretPolicy::default(),
        parts: vec![],
        sidecars: sidecars.map(|spec| Sidecars {
            docker: "docker".into(),
            specs: vec![spec],
        }),
        dependency_policy: Default::default(),
        test_mode: Default::default(),
    })
    .unwrap()
}

/// dbt-01: upstream renamed `amount` to `amount_cents`; the base fails,
/// the fix reads the new column.
fn fixed_rename() -> Repo {
    let repo = Repo::new(
        "dbt-shop",
        &[(
            "seeds/raw_payments.csv",
            "payment_method,amount\n",
            "payment_method,amount_cents\n",
        )],
    );
    repo.replace(
        "models/staging/stg_payments.sql",
        "    amount / 100.0 as amount",
        "    amount_cents / 100.0 as amount",
    );
    repo
}

fn step_ms(report: &GateReport, name: StepName) -> u128 {
    report
        .steps
        .iter()
        .find(|s| s.name == name)
        .map_or(0, |s| s.duration.as_millis())
}

/// One row of the timings table in `eval/data-pipeline/README.md`.
fn row(target: &str, variant: &str, report: &GateReport, elapsed: Duration) {
    println!(
        "| {target} | {variant} | {} | {} | {} | {} |",
        if report.passed() { "pass" } else { "FAIL" },
        step_ms(report, StepName::Lint),
        step_ms(report, StepName::Test),
        elapsed.as_millis()
    );
    for s in report
        .steps
        .iter()
        .filter(|s| s.status == StepStatus::Failed)
    {
        println!(
            "  {:?}: {}",
            s.name,
            s.detail.lines().take(8).collect::<Vec<_>>().join("\n    ")
        );
    }
}

fn timed(
    repo: &Repo,
    prof: &ResolvedProfile,
    sidecar: Option<SidecarSpec>,
) -> (GateReport, Duration) {
    let started = Instant::now();
    let report = gate(repo, prof, sidecar);
    (report, started.elapsed())
}

#[test]
fn dbt_shop_passes_the_sandboxed_gate_on_duckdb() {
    if !docker_ready(&[IMAGE]) {
        return;
    }
    let prof = dbt_profile("duckdb");
    let repo = fixed_rename();
    let (report, elapsed) = timed(&repo, &prof, None);
    row("duckdb", "dbt-01 fix", &report, elapsed);
    assert!(report.passed());
    assert!(
        repo.dir().join(DUCKDB_FILE).exists(),
        "built on the gate's DuckDB"
    );
    // The marts are recorded on the base and compared in the sandbox too.
    let test = report
        .steps
        .iter()
        .find(|s| s.name == StepName::Test)
        .unwrap();
    assert!(
        !test.detail.contains("Golden Master not recorded"),
        "{}",
        test.detail
    );

    // The repo's profiles.yml is not the gate's: a patch may not touch it.
    let edits = fixed_rename();
    edits.replace(
        "profiles.yml",
        "path: target/shop.duckdb",
        "path: md:prod_warehouse",
    );
    let (report, elapsed) = timed(&edits, &prof, None);
    row("duckdb", "fix + edits profiles.yml", &report, elapsed);
    assert!(!report.passed());
    let deps = report
        .steps
        .iter()
        .find(|s| s.status == StepStatus::Failed)
        .unwrap();
    assert!(deps.detail.contains("profiles.yml"), "{}", deps.detail);
}

#[test]
fn dbt_shop_passes_the_sandboxed_gate_on_a_postgres_sidecar() {
    if !docker_ready(&[IMAGE, POSTGRES]) {
        return;
    }
    let prof = dbt_profile("postgres");
    let fixed = fixed_rename();
    let (report, elapsed) = timed(&fixed, &prof, Some(postgres()));
    row("postgres sidecar", "dbt-01 fix", &report, elapsed);
    assert!(report.passed());
    // dbt built on the sidecar, not on a DuckDB file of the gate's profile.
    assert!(!fixed.dir().join(DUCKDB_FILE).exists());

    // On the sidecar the base really fails: an unrelated patch passes only
    // because the base fails the same way (no repro here), not for want of
    // a database.
    let unfixed = Repo::new(
        "dbt-shop",
        &[(
            "seeds/raw_payments.csv",
            "payment_method,amount\n",
            "payment_method,amount_cents\n",
        )],
    );
    unfixed.replace(
        "models/staging/stg_customers.sql",
        "select",
        "-- tidied\nselect",
    );
    let (report, elapsed) = timed(&unfixed, &prof, Some(postgres()));
    row("postgres sidecar", "unrelated patch", &report, elapsed);
    let test = report
        .steps
        .iter()
        .find(|s| s.name == StepName::Test)
        .unwrap();
    assert!(test.fails_on_base, "{}", test.detail);
    // The base fails in the model reading the renamed column, not on a
    // missing database.
    assert!(test.detail.contains("stg_payments"), "{}", test.detail);
}

/// `dbt-shop` with `dbt_utils`, pinned in `package-lock.yml`, and a model
/// that needs it: without the package, `dbt parse` fails.
fn with_packages() -> Repo {
    let repo = Repo::new(
        "dbt-shop",
        &[(
            "seeds/raw_payments.csv",
            "payment_method,amount\n",
            "payment_method,amount_cents\n",
        )],
    );
    repo.write(
        "packages.yml",
        "packages:\n  - package: dbt-labs/dbt_utils\n    version: 1.3.0\n",
    );
    repo.write(
        "package-lock.yml",
        "packages:\n  - name: dbt_utils\n    package: dbt-labs/dbt_utils\n    version: 1.3.0\n\
         sha1_hash: 226ae69cdfbc9367e2aa2c472b01f99dbce11de0\n",
    );
    repo.write(
        "models/staging/stg_order_keys.sql",
        "select {{ dbt_utils.generate_surrogate_key(['order_id']) }} as order_key, order_id\n\
         from {{ ref('stg_orders') }}\n",
    );
    repo.commit_base("dbt_utils");
    // The patch: dbt-01's fix again.
    repo.replace(
        "models/staging/stg_payments.sql",
        "    amount / 100.0 as amount",
        "    amount_cents / 100.0 as amount",
    );
    repo
}

/// The profile's fetch, as the worker runs it before the agent starts
/// (`fetch_base` in aegis-lifecycle), into the job's `dbt_packages/`.
fn fetch_packages(prof: &ResolvedProfile, sandbox: &Sandbox, tree: &Path, log: &Path) -> bool {
    let fetch = fetch_step(prof);
    let session = fetch.egress.start().unwrap();
    let ran = session
        .fetch(
            sandbox,
            &fetch.command,
            tree,
            log,
            Duration::from_secs(300),
            CancelToken::new(),
        )
        .unwrap();
    if !ran.exit.success() {
        eprintln!(
            "{}\nproxy:\n{}",
            std::fs::read_to_string(&ran.log).unwrap_or_default(),
            session.log()
        );
    }
    ran.exit.success()
}

fn fetch_step(prof: &ResolvedProfile) -> FetchStep {
    FetchStep {
        egress: Egress {
            docker: "docker".into(),
            proxy_image: PROXY.into(),
            allow: prof.fetch_hosts.clone(),
            ready_timeout: Egress::DEFAULT_READY_TIMEOUT,
        },
        command: prof.fetch.command().unwrap().render(&[]).unwrap(),
        audit_hosts: vec![],
    }
}

#[test]
fn a_dbt_project_with_packages_fetches_them_once_and_tests_offline() {
    if !docker_ready(&[IMAGE, PROXY]) {
        return;
    }
    // The repo names no fetch: a dbt project gets `dbt deps` (#777).
    let prof = profile(
        Language::Python,
        &dbt_profile_toml("duckdb").replace("fetch = false\n", ""),
    );
    let repo = with_packages();
    let packages = repo.work().join("deps").join("dbt_packages");
    std::fs::create_dir_all(&packages).unwrap();
    let sb = sandbox_with(&prof, vec![(packages.clone(), "/work/dbt_packages".into())]);
    assert!(fetch_packages(
        &prof,
        &sb,
        &repo.dir(),
        &repo.work().join("fetch.log")
    ));
    assert!(packages.join("dbt_utils").join("dbt_project.yml").exists());
    // Installed outside the tree, so neither the patch nor the base copy
    // carries them; both read the same directory.
    assert!(!repo.dir().join("dbt_packages/dbt_utils").exists());

    let started = Instant::now();
    let report = gate_in(&repo, &prof, None, sb.clone(), Some(fetch_step(&prof)));
    row(
        "duckdb",
        "dbt_utils, dbt-01 fix",
        &report,
        started.elapsed(),
    );
    assert!(report.passed());
    // The patch leaves the packages alone: no second fetch in the gate.
    let deps = report.step(StepName::Dependencies).unwrap();
    assert!(matches!(deps.status, StepStatus::Skipped(_)), "{deps:?}");

    // A patch that moves the package goes through the dependency check.
    repo.replace("packages.yml", "1.3.0", "1.4.2");
    repo.replace("package-lock.yml", "1.3.0", "1.4.2");
    let report = gate_in(&repo, &prof, None, sb, Some(fetch_step(&prof)));
    let deps = report.step(StepName::Dependencies).unwrap();
    assert_eq!(deps.status, StepStatus::Failed, "{report}");
    assert!(
        deps.detail.contains("dbt-labs/dbt_utils"),
        "{}",
        deps.detail
    );
}

#[test]
fn a_dbt_project_with_packages_but_no_lock_is_refused_at_the_fetch() {
    if !docker_ready(&[IMAGE, PROXY]) {
        return;
    }
    let prof = profile(
        Language::Python,
        &dbt_profile_toml("duckdb").replace("fetch = false\n", ""),
    );
    let repo = with_packages();
    std::fs::remove_file(repo.dir().join("package-lock.yml")).unwrap();
    let packages = repo.work().join("deps").join("dbt_packages");
    std::fs::create_dir_all(&packages).unwrap();
    let sb = sandbox_with(&prof, vec![(packages.clone(), "/work/dbt_packages".into())]);
    let log = repo.work().join("fetch.log");
    assert!(!fetch_packages(&prof, &sb, &repo.dir(), &log));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("needs a package-lock.yml"), "{text}");
    // Nothing resolved anew, nothing written into the tree.
    assert!(!repo.dir().join("package-lock.yml").exists());
}

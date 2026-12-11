//! A fixture repo under git: the base revision is committed, the patch is
//! left in the working tree, as the gate sees an agent's work.

#![allow(dead_code)] // each test binary uses a different part

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use aegis_gate::{
    AuditPolicy, CancelToken, GateReport, GateRequest, ReferenceGroup, Repro, Sandbox, StepName,
    StepStatus, run_gate,
};
use aegis_lang::{Language, ProfileOverrides, Profiles, ResolvedProfile};

pub struct Repo {
    root: PathBuf,
}

pub fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[path = "../../../../tests/fixture_copy.rs"]
mod fixture_copy;
use fixture_copy::copy_fixture as copy_dir;

impl Repo {
    /// `tests/fixtures/<name>` with `base_edits` committed as the base.
    pub fn new(name: &str, base_edits: &[(&str, &str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "aegis-gate-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(name);
        let repo = Self { root };
        copy_dir(&fixture, &repo.dir());
        repo.write(
            ".gitignore",
            // dbt writes `logs/dbt.log` and installs into `dbt_packages/`;
            // a second gate run on the same repo must not see them (#773).
            "target/\n__pycache__/\n.pytest_cache/\nlcov.info\ncoverage.xml\nlogs/\ndbt_packages/\n",
        );
        for (file, from, to) in base_edits {
            repo.replace(file, from, to);
        }
        git(&repo.dir(), &["init", "-q", "-b", "main"]);
        git(&repo.dir(), &["add", "-A"]);
        git(
            &repo.dir(),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-qm",
                "base",
            ],
        );
        repo
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join("repo")
    }

    pub fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    pub fn write(&self, file: &str, text: &str) {
        let path = self.dir().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir().join(file)).unwrap()
    }

    pub fn replace(&self, file: &str, from: &str, to: &str) {
        let text = self.read(file);
        assert!(text.contains(from), "`{from}` not in {file}");
        self.write(file, &text.replacen(from, to, 1));
    }

    pub fn gate(&self, profile: &ResolvedProfile, repro: Option<&Repro>) -> GateReport {
        self.gate_with(
            profile,
            repro,
            Duration::from_secs(600),
            CancelToken::new(),
            vec![],
        )
    }

    pub fn gate_with(
        &self,
        profile: &ResolvedProfile,
        repro: Option<&Repro>,
        step_timeout: Duration,
        cancel: CancelToken,
        env: Vec<(String, String)>,
    ) -> GateReport {
        self.gate_in(profile, repro, step_timeout, cancel, env, None)
    }

    pub fn gate_in(
        &self,
        profile: &ResolvedProfile,
        repro: Option<&Repro>,
        step_timeout: Duration,
        cancel: CancelToken,
        env: Vec<(String, String)>,
        sandbox: Option<Sandbox>,
    ) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                repro,
                step_timeout,
                cancel,
                env,
                sandbox,
                ..GateOptions::default()
            },
        )
    }

    /// A file next to the repo and the work directory, outside both.
    pub fn outside(&self, name: &str, text: &str) -> PathBuf {
        let path = self.root.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// The gate with the state an OpenTofu plan runs against (#745).
    pub fn gate_with_state(
        &self,
        profile: &ResolvedProfile,
        repro: Option<&Repro>,
        state: &Path,
    ) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                repro,
                tofu_state: Some(state),
                ..GateOptions::default()
            },
        )
    }

    /// The gate with the repo's own audit policy (#159).
    pub fn gate_auditing(&self, profile: &ResolvedProfile, audit: AuditPolicy) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                audit,
                ..GateOptions::default()
            },
        )
    }

    /// The gate with `tests` declared as allowed test changes (#105).
    pub fn gate_allowing(&self, profile: &ResolvedProfile, tests: &[&str]) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                allowed_tests: tests,
                ..GateOptions::default()
            },
        )
    }

    /// The gate with a reproduction and `tests` declared as allowed test
    /// changes.
    pub fn gate_declaring(
        &self,
        profile: &ResolvedProfile,
        repro: Option<&Repro>,
        tests: &[&str],
    ) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                repro,
                allowed_tests: tests,
                ..GateOptions::default()
            },
        )
    }

    /// The gate with `groups` declared as allowed reference changes (#147),
    /// each a directory and a test name pattern.
    pub fn gate_grouping(&self, profile: &ResolvedProfile, groups: &[(&str, &str)]) -> GateReport {
        let groups: Vec<ReferenceGroup> = groups
            .iter()
            .map(|(dir, tests)| ReferenceGroup {
                dir: (*dir).to_owned(),
                tests: (*tests).to_owned(),
            })
            .collect();
        self.gate_full(
            profile,
            GateOptions {
                reference_groups: &groups,
                ..GateOptions::default()
            },
        )
    }

    /// Commits what is in the tree on `main`: more of the base.
    /// The gate under a dependency policy (#500).
    pub fn gate_under(
        &self,
        profile: &ResolvedProfile,
        policy: aegis_gate::DependencyPolicy,
    ) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                dependency_policy: policy,
                ..GateOptions::default()
            },
        )
    }

    /// The gate of a feature (#676): `repro` as its acceptance tests,
    /// under `policy`.
    pub fn gate_feature(
        &self,
        profile: &ResolvedProfile,
        repro: Option<&Repro>,
        policy: aegis_gate::DependencyPolicy,
    ) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                repro,
                dependency_policy: policy,
                test_mode: aegis_gate::TestMode::Acceptance,
                ..GateOptions::default()
            },
        )
    }

    /// The gate of an upgrade job (#755): `repro` as regression tests.
    pub fn gate_upgrade(&self, profile: &ResolvedProfile, repro: Option<&Repro>) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                repro,
                test_mode: aegis_gate::TestMode::Upgrade,
                ..GateOptions::default()
            },
        )
    }

    /// [`Repo::gate_feature`] in `sandbox`, under the locked policy.
    pub fn gate_feature_in(
        &self,
        profile: &ResolvedProfile,
        repro: Option<&Repro>,
        sandbox: Sandbox,
    ) -> GateReport {
        self.gate_full(
            profile,
            GateOptions {
                repro,
                sandbox: Some(sandbox),
                dependency_policy: aegis_gate::DependencyPolicy::AllowProposed(vec![]),
                test_mode: aegis_gate::TestMode::Acceptance,
                ..GateOptions::default()
            },
        )
    }

    pub fn commit_base(&self, message: &str) {
        git(&self.dir(), &["add", "-A"]);
        git(
            &self.dir(),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-qm",
                message,
            ],
        );
    }

    fn gate_full(&self, profile: &ResolvedProfile, options: GateOptions<'_>) -> GateReport {
        let GateOptions {
            repro,
            step_timeout,
            cancel,
            env,
            sandbox,
            allowed_tests,
            reference_groups,
            audit,
            dependency_policy,
            test_mode,
            tofu_state,
        } = options;
        let allowed = BTreeSet::new();
        let dir = self.dir();
        let work = self.work();
        run_gate(&GateRequest {
            tofu_state,
            repo: &dir,
            base: "main",
            profile,
            allowed: &allowed,
            repro,
            work_dir: &work,
            env,
            step_timeout,
            cancel,
            sandbox,
            fetch: None,
            build_cache: None,
            allowed_tests: allowed_tests.iter().map(|t| (*t).to_owned()).collect(),
            reference_groups: reference_groups.to_vec(),
            sonar: None,
            audit,
            scope: aegis_gate::ScopePolicy::default(),
            secrets: aegis_gate::SecretPolicy::default(),
            parts: vec![],
            sidecars: None,
            dependency_policy,
            test_mode,
        })
        .unwrap()
    }
}

/// What a test's gate runs with besides the profile; by default ten
/// minutes a step and nothing declared.
struct GateOptions<'a> {
    repro: Option<&'a Repro>,
    step_timeout: Duration,
    cancel: CancelToken,
    env: Vec<(String, String)>,
    sandbox: Option<Sandbox>,
    allowed_tests: &'a [&'a str],
    reference_groups: &'a [ReferenceGroup],
    audit: AuditPolicy,
    dependency_policy: aegis_gate::DependencyPolicy,
    test_mode: aegis_gate::TestMode,
    tofu_state: Option<&'a Path>,
}

impl Default for GateOptions<'_> {
    fn default() -> Self {
        Self {
            repro: None,
            step_timeout: Duration::from_secs(600),
            cancel: CancelToken::new(),
            env: vec![],
            sandbox: None,
            allowed_tests: &[],
            reference_groups: &[],
            audit: AuditPolicy::default(),
            dependency_policy: Default::default(),
            test_mode: Default::default(),
            tofu_state: None,
        }
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn profile(language: Language, overrides: &str) -> ResolvedProfile {
    let overrides: ProfileOverrides = toml::from_str(overrides).unwrap();
    Profiles::builtin()
        .unwrap()
        .get(language)
        .unwrap()
        .resolve(&overrides)
        .unwrap()
}

/// Status of every step, in order, for one-line assertions.
pub fn statuses(report: &GateReport) -> Vec<(StepName, StepStatus)> {
    report
        .steps
        .iter()
        .map(|s| (s.name, s.status.clone()))
        .collect()
}

/// Whether every program can be started. When one is missing the test is
/// skipped locally, but fails when `AEGIS_REQUIRE_PROFILE_TOOLS=1` (CI).
pub fn tools_available(checks: &[&[&str]]) -> bool {
    let missing: Vec<String> = checks
        .iter()
        .filter(|argv| {
            !Command::new(argv[0])
                .args(&argv[1..])
                .output()
                .is_ok_and(|o| o.status.success())
        })
        .map(|argv| argv.join(" "))
        .collect();
    if missing.is_empty() {
        return true;
    }
    assert!(
        std::env::var("AEGIS_REQUIRE_PROFILE_TOOLS").as_deref() != Ok("1"),
        "required tools missing: {missing:?}"
    );
    eprintln!("skipping: tools missing: {missing:?}");
    false
}

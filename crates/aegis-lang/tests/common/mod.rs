//! Helpers for the fixture tests: a throwaway copy of a fixture repo and a
//! clean environment for the commands a profile runs.

#![allow(dead_code)] // each test binary uses a different part

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

/// Variables the outer `cargo test` / `cargo llvm-cov` set that must not
/// leak into the fixture's build or test run.
const INHERITED: &[&str] = &[
    "RUSTFLAGS",
    "CARGO_ENCODED_RUSTFLAGS",
    "RUSTDOCFLAGS",
    "RUSTC_WRAPPER",
    "RUSTC_WORKSPACE_WRAPPER",
    "LLVM_PROFILE_FILE",
    "CARGO_LLVM_COV",
    "CARGO_LLVM_COV_TARGET_DIR",
    "CARGO_BUILD_TARGET_DIR",
];

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// A fresh copy of `tests/fixtures/<name>`, with its own build dir.
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "aegis-fixture-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        copy_dir(&fixture(name), &root.join("repo"));
        Self { root }
    }

    pub fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    pub fn run(&self, argv: &[String]) -> Output {
        // Some runners point XDG_RUNTIME_DIR at a directory that does not
        // exist; NuGet keeps its shared-memory locks there.
        let runtime = self.root.join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .current_dir(self.repo())
            .env("CARGO_TARGET_DIR", self.root.join("target"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            // Never download another Go toolchain for the fixture.
            .env("GOTOOLCHAIN", "local")
            // English, quiet output from the .NET CLI.
            .env("DOTNET_CLI_UI_LANGUAGE", "en")
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .env("DOTNET_NOLOGO", "1")
            // #469: the tests of one binary build fixtures in parallel, and
            // by default every `dotnet` build hands work to MSBuild nodes
            // and a compiler server that outlive it and are shared between
            // builds. Each build here runs on its own.
            .env("MSBUILDDISABLENODEREUSE", "1")
            .env("DOTNET_CLI_USE_MSBUILD_SERVER", "0")
            .env("UseSharedCompilation", "false")
            .env("XDG_RUNTIME_DIR", &runtime);
        for var in INHERITED {
            cmd.env_remove(var);
        }
        cmd.output()
            .unwrap_or_else(|e| panic!("cannot run {argv:?}: {e}"))
    }

    pub fn run_ok(&self, step: &str, argv: &[String]) -> Output {
        let out = self.run(argv);
        assert!(
            out.status.success(),
            "{step} failed: {argv:?}\n{}{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
            self.build_output(argv)
        );
        out
    }

    /// `run_ok` for a step that downloads (#862): a registry that is slow
    /// or down for a minute fails one attempt, not the test. Each failure
    /// is printed. `refresh` goes after the program on later attempts, for
    /// a tool that caches a failed download (Maven's `-U`). Offline steps
    /// keep `run_ok`: they must not need this.
    pub fn run_ok_retrying(&self, step: &str, argv: &[String], refresh: &[&str]) -> Output {
        const ATTEMPTS: u32 = 3;
        let mut again = argv.to_vec();
        again.splice(1..1, refresh.iter().map(|f| (*f).to_owned()));
        for attempt in 1..ATTEMPTS {
            let current = if attempt == 1 { argv } else { &again };
            let out = self.run(current);
            if out.status.success() {
                return out;
            }
            eprintln!(
                "{step} failed (attempt {attempt} of {ATTEMPTS}), retrying: {current:?}\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            std::thread::sleep(std::time::Duration::from_secs(10 * u64::from(attempt)));
        }
        self.run_ok(step, &again)
    }

    /// #469: a `dotnet test` whose build fails in MSBuild itself rather
    /// than in the compiler prints only "Build failed with exit code: 1.",
    /// so the build is run again on its own, with its log, to show why.
    fn build_output(&self, argv: &[String]) -> String {
        if argv.get(..2) != Some(&["dotnet".to_string(), "test".to_string()]) {
            return String::new();
        }
        let build: Vec<String> = ["dotnet", "build", "--no-restore", "-v:n"]
            .map(String::from)
            .to_vec();
        let out = self.run(&build);
        format!(
            "\n--- {build:?} ({}) ---\n{}{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[path = "../../../../tests/fixture_copy.rs"]
mod fixture_copy;
use fixture_copy::copy_fixture as copy_dir;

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

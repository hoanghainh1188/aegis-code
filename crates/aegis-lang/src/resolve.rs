//! Per-repo overrides on top of a profile (ADR 0004 §1). The repo's own CI
//! commands win; a step the repo does not have is skipped and reported,
//! never invented.

use serde::Deserialize;

use crate::profile::{
    check_audit, check_gate, check_image, check_repo_path, check_tree, check_upgrade,
};
use crate::{
    CommandTemplate, Coverage, DependencyTree, FileMatch, GateSteps, LangError, Language,
    Placeholder, Profile, TestOutput,
};

/// A command from the repo, or `false` to turn the step off.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum StepOverride {
    Run(CommandTemplate),
    Enabled(bool),
}

/// The repo's own dependency tree command (Gradle instead of Maven), or
/// `false` when the repo locks every dependency (`gradle.lockfile`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum TreeOverride {
    Run(DependencyTree),
    Enabled(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateOverrides {
    pub format: Option<StepOverride>,
    pub lint: Option<StepOverride>,
    pub typecheck: Option<StepOverride>,
    pub repro_test: Option<StepOverride>,
    /// What the output of an overridden `repro_test` matches when it ran a
    /// test (#235): without it, a repo's own command has no such check.
    pub repro_ran: Option<String>,
    pub test: Option<StepOverride>,
    pub coverage: Option<StepOverride>,
    /// Output format of an overridden `test` command.
    pub test_output: Option<TestOutput>,
    /// A test binary with its own harness (typst's `tests`): a regex whose
    /// one group is a failing test's name, read on top of `test_output`.
    pub test_failure: Option<String>,
    /// The line such a harness ends with, so its binary counts as finished
    /// without libtest's `test result:`. Needs `test_failure`.
    pub test_finished: Option<String>,
    /// Rewrites the reference output (images, hashes) of the tests matched
    /// by `{test}`, a regex `^(a|b)$` of the tests the agent declares as
    /// allowed changes (#105). Needs `reference_dirs`.
    pub update_references: Option<CommandTemplate>,
    /// The only directories `update_references` may write.
    #[serde(default)]
    pub reference_dirs: Vec<String>,
    /// How many times a suspected new failure runs again (#306).
    pub reruns: Option<u32>,
    /// Writes dbt's `target/manifest.json` (`dbt parse`), so the gate can
    /// compare the project's tests on the base and the patch (#761). With
    /// `test_output = "dbt"` and no such command, `lint` is used.
    pub test_manifest: Option<CommandTemplate>,
    /// Compare the project's marts with the base revision's (#763, ADR
    /// 0022 prerequisite 4); on by default with `test_output = "dbt"`.
    pub golden_master: Option<bool>,
    /// The database of the `profiles.yml` the gate writes for a dbt
    /// project (#764, ADR 0022 Decision 6); DuckDB by default.
    pub dbt_target: Option<DbtTarget>,
}

/// The offline CI target of the `profiles.yml` the gate supplies to a dbt
/// project (#764): never the repo's own, which may hold credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DbtTarget {
    /// In-process DuckDB, a file under the project's `target/`.
    Duckdb,
    /// A PostgreSQL sidecar (ADR 0013), reached through the `PG*`
    /// variables its `test_env` sets.
    Postgres,
}

/// How the gate updates the reference outputs of declared tests (#105).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceUpdate {
    pub command: CommandTemplate,
    pub dirs: Vec<String>,
}

/// How a test binary with its own harness reports (#104), checked when the
/// profile is resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomHarness {
    pub failure: String,
    pub finished: Option<String>,
}

/// The language part of `RepoConfig` (#16, #24).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileOverrides {
    #[serde(default)]
    pub gate: GateOverrides,
    pub edit_format: Option<StepOverride>,
    /// Whether the repo's `edit_format` reads stdin (see `[edit] stdin`).
    /// Without it an overridden command takes `{file}`, the profile's keeps
    /// the profile's mode.
    pub edit_stdin: Option<bool>,
    pub fetch: Option<StepOverride>,
    /// Hosts added to the profile's `fetch_hosts`, e.g. `github.com` for a
    /// repo with git dependencies.
    #[serde(default)]
    pub fetch_hosts: Vec<String>,
    pub audit: Option<StepOverride>,
    /// The CVE job's upgrade command (#501), e.g. for a Gradle build.
    pub upgrade: Option<StepOverride>,
    pub tree: Option<TreeOverride>,
    /// Required when the coverage command is overridden.
    pub coverage: Option<Coverage>,
    pub image: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    NotInProfile,
    DisabledByRepo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Run(CommandTemplate),
    Skipped(SkipReason),
}

impl Step {
    pub fn command(&self) -> Option<&CommandTemplate> {
        match self {
            Self::Run(c) => Some(c),
            Self::Skipped(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatePlan {
    pub format: Step,
    pub lint: Step,
    pub typecheck: Step,
    pub repro_test: Step,
    /// The profile's `repro_ran`; none when the repo gives its own
    /// `repro_test`, whose output may read differently.
    pub repro_ran: Option<String>,
    /// Never skipped: a gate without tests proves nothing.
    pub test: CommandTemplate,
    pub coverage: Step,
    /// Repos the profile's coverage command does not run on; empty when
    /// the repo gives its own command.
    pub coverage_skip: Vec<FileMatch>,
    pub test_output: Option<TestOutput>,
    pub harness: Option<CustomHarness>,
    pub update_references: Option<ReferenceUpdate>,
    /// Runs of a suspected new failure on its own, each through
    /// `repro_test`; it is broken only when it fails in all (#306).
    pub reruns: u32,
    /// Writes dbt's manifest, for a repo whose tests the gate reads as
    /// dbt's: the repo's `test_manifest`, else its `lint` (#761).
    pub test_manifest: Option<CommandTemplate>,
    /// Record the marts on the base revision and compare the patch's with
    /// them (#763): a dbt repo's, unless it turns it off.
    pub golden_master: bool,
    /// The `profiles.yml` the gate supplies, for a dbt repo only (#764).
    pub dbt_target: Option<DbtTarget>,
}

/// Reruns of a suspected new failure when neither profile nor repo says.
pub const DEFAULT_RERUNS: u32 = 3;
/// The most a profile or repo may ask for: each is a run of the tests.
pub const MAX_RERUNS: u32 = 10;

impl GatePlan {
    /// Whether `output` of `repro_test` shows it ran no test: the id
    /// selected none, though the runner exited 0 (#235).
    pub fn repro_ran_nothing(&self, output: &str) -> bool {
        self.repro_ran
            .as_deref()
            .and_then(|p| regex::Regex::new(p).ok())
            .is_some_and(|ran| !ran.is_match(output))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProfile {
    pub profile: Profile,
    pub gate: GatePlan,
    pub edit_format: Step,
    /// `edit_format` reads the file on stdin and prints it on stdout.
    pub edit_stdin: bool,
    pub fetch: Step,
    /// The profile's `fetch_hosts` and the repo's, in that order.
    pub fetch_hosts: Vec<String>,
    pub audit: Step,
    /// Raises `{package}` to `{version}` for a CVE job (#501).
    pub upgrade: Step,
    /// Resolved before and after the patch when it changes a file of
    /// `on_change` (#80).
    pub tree: Option<DependencyTree>,
    pub coverage: Option<Coverage>,
    pub image: String,
}

/// Hosts `dbt deps` reaches (#777): the Hub's index, the tarballs it points
/// to, and git packages on GitHub. Others go in the repo's `fetch_hosts`.
pub const DBT_FETCH_HOSTS: [&str; 3] = ["hub.getdbt.com", "codeload.github.com", "github.com"];

/// A dbt project's fetch when the repo names none (#777): `dbt deps`, run
/// from Python so that the gate's `dbt_packages/` mount survives it. dbt
/// empties its install directory and then removes it, which a mount point
/// refuses (`EBUSY`) once it is empty; that refusal is the only one let
/// through. Without `package-lock.yml`, `dbt deps` would resolve the
/// packages anew and write the lock into the tree, so it is refused; a
/// project with no packages has nothing to fetch.
const DBT_FETCH: &str = r#"import errno, os, sys
if not any(os.path.isfile(f) for f in ("packages.yml", "dependencies.yml")):
    sys.exit(0)
if not os.path.isfile("package-lock.yml"):
    sys.exit("aegis: packages.yml or dependencies.yml needs a package-lock.yml: "
             "run `dbt deps` and commit it")
from dbt_common.clients import system
rmtree = system.rmtree
def keep_mount(path):
    try:
        return rmtree(path)
    except OSError as e:
        if e.errno != errno.EBUSY or not os.path.isdir(path) or os.listdir(path):
            raise
system.rmtree = keep_mount
from dbt.cli.main import dbtRunner
sys.exit(0 if dbtRunner().invoke(["deps"]).success else 1)
"#;

/// What a dbt project adds to the Python profile's dependencies (#777):
/// its packages, installed in the tree's `dbt_packages/` and kept outside
/// it like a venv, and the files that change them.
fn with_dbt_packages(profile: &Profile) -> Profile {
    let mut p = profile.clone();
    let add = |list: &mut Vec<String>, items: &[&str]| {
        for item in items {
            if !list.iter().any(|x| x == item) {
                list.push((*item).to_owned());
            }
        }
    };
    let deps = &mut p.dependencies;
    add(&mut deps.dirs, &["dbt_packages"]);
    add(&mut deps.manifests, &["packages.yml", "dependencies.yml"]);
    add(&mut deps.lockfiles, &["package-lock.yml"]);
    p
}

impl Profile {
    pub fn resolve(&self, overrides: &ProfileOverrides) -> Result<ResolvedProfile, LangError> {
        let invalid = |message: String| LangError::InvalidOverrides {
            language: self.language,
            message,
        };
        let o = &overrides.gate;
        let gate = GatePlan {
            format: step(&self.gate.format, &o.format).map_err(invalid)?,
            lint: step(&self.gate.lint, &o.lint).map_err(invalid)?,
            typecheck: step(&self.gate.typecheck, &o.typecheck).map_err(invalid)?,
            repro_test: step(&self.gate.repro_test, &o.repro_test).map_err(invalid)?,
            repro_ran: match &o.repro_test {
                // The repo's own command, or none: only its own pattern.
                Some(StepOverride::Run(_) | StepOverride::Enabled(false)) => o.repro_ran.clone(),
                _ => o.repro_ran.clone().or_else(|| self.gate.repro_ran.clone()),
            },
            test: match step(&Some(self.gate.test.clone()), &o.test).map_err(invalid)? {
                Step::Run(c) => c,
                Step::Skipped(_) => return Err(invalid("gate.test cannot be turned off".into())),
            },
            coverage: step(&self.gate.coverage, &o.coverage).map_err(invalid)?,
            coverage_skip: match &o.coverage {
                Some(StepOverride::Run(_)) => Vec::new(),
                _ => self.gate.coverage_skip.clone(),
            },
            // A repo's own test command may print differently: its format
            // is used only when the repo names it.
            test_output: match &o.test {
                Some(StepOverride::Run(_)) => o.test_output,
                _ => o.test_output.or(self.gate.test_output),
            },
            harness: harness(o).map_err(invalid)?,
            update_references: reference_update(o).map_err(invalid)?,
            reruns: o.reruns.or(self.gate.reruns).unwrap_or(DEFAULT_RERUNS),
            test_manifest: None,
            golden_master: false,
            dbt_target: None,
        };
        let test_manifest = match (&o.test_manifest, gate.test_output) {
            (Some(c), _) => Some(c.clone()),
            (None, Some(TestOutput::Dbt)) => gate.lint.command().cloned(),
            (None, _) => None,
        };
        // A dbt project's data tests live in YAML, out of reach of the
        // failing-test comparison: without the manifest, a patch could
        // drop or widen one unseen (ADR 0022 prerequisite 2).
        if gate.test_output == Some(TestOutput::Dbt) && test_manifest.is_none() {
            return Err(invalid(
                "gate.test_output = \"dbt\" needs gate.test_manifest (`dbt parse`), or a \
                 gate.lint that is `dbt parse`"
                    .into(),
            ));
        }
        if let Some(c) = &test_manifest {
            c.check_placeholders(&[], &[])
                .map_err(|e| invalid(format!("gate.test_manifest: {e}")))?;
        }
        let dbt = gate.test_output == Some(TestOutput::Dbt);
        if o.golden_master == Some(true) && !dbt {
            return Err(invalid(
                "gate.golden_master compares a dbt project's marts: it needs \
                 gate.test_output = \"dbt\""
                    .into(),
            ));
        }
        if o.dbt_target.is_some() && !dbt {
            return Err(invalid(
                "gate.dbt_target writes a dbt profile: it needs gate.test_output = \"dbt\"".into(),
            ));
        }
        let gate = GatePlan {
            test_manifest,
            golden_master: dbt && o.golden_master != Some(false),
            dbt_target: dbt.then(|| o.dbt_target.unwrap_or(DbtTarget::Duckdb)),
            ..gate
        };
        if !(1..=MAX_RERUNS).contains(&gate.reruns) {
            return Err(invalid(format!(
                "gate.reruns must be between 1 and {MAX_RERUNS}"
            )));
        }
        if gate.harness.is_some() && gate.test_output.is_none() {
            return Err(invalid(
                "gate.test_failure reads on top of a test_output".into(),
            ));
        }
        check_gate(&GateSteps {
            format: gate.format.command().cloned(),
            lint: gate.lint.command().cloned(),
            typecheck: gate.typecheck.command().cloned(),
            repro_test: gate.repro_test.command().cloned(),
            repro_ran: gate.repro_ran.clone(),
            test: gate.test.clone(),
            coverage: gate.coverage.command().cloned(),
            coverage_skip: Vec::new(),
            test_output: gate.test_output,
            reruns: Some(gate.reruns),
        })
        .map_err(invalid)?;

        let coverage_overridden = matches!(o.coverage, Some(StepOverride::Run(_)));
        if let Some(c) = &overrides.coverage {
            check_repo_path(&c.path).map_err(|e| invalid(format!("coverage.path: {e}")))?;
        }
        let coverage = match (&gate.coverage, &overrides.coverage) {
            (Step::Skipped(_), _) => None,
            (Step::Run(_), Some(c)) => Some(c.clone()),
            (Step::Run(_), None) if coverage_overridden => {
                return Err(invalid(
                    "a coverage command needs [coverage] format and path".into(),
                ));
            }
            (Step::Run(_), None) => self.coverage.clone(),
        };

        let edit_format = step(&self.edit.format, &overrides.edit_format).map_err(invalid)?;
        let edit_stdin = match &overrides.edit_format {
            Some(StepOverride::Run(_)) => overrides.edit_stdin.unwrap_or(false),
            _ => overrides.edit_stdin.unwrap_or(self.edit.stdin),
        };
        if let Some(c) = edit_format.command() {
            let required: &[Placeholder] = if edit_stdin {
                &[]
            } else {
                &[Placeholder::File]
            };
            c.check_placeholders(&[Placeholder::File], required)
                .map_err(|e| invalid(format!("edit_format: {e}")))?;
        }
        let fetch = match (dbt, &overrides.fetch) {
            (true, None) => Step::Run(
                CommandTemplate::try_from(vec!["python".into(), "-c".into(), DBT_FETCH.into()])
                    .expect("a valid command"),
            ),
            _ => step(&self.dependencies.fetch, &overrides.fetch).map_err(invalid)?,
        };
        let mut fetch_hosts = self.dependencies.fetch_hosts.clone();
        if dbt {
            fetch_hosts.extend(DBT_FETCH_HOSTS.map(str::to_owned));
        }
        for host in &overrides.fetch_hosts {
            if !plain_host(host) {
                return Err(invalid(format!("fetch_hosts: `{host}` is not a host name")));
            }
            if !fetch_hosts.contains(host) {
                fetch_hosts.push(host.clone());
            }
        }
        if let Some(c) = fetch.command() {
            c.check_placeholders(&[], &[])
                .map_err(|e| invalid(format!("fetch: {e}")))?;
        }
        let audit = step(&self.dependencies.audit, &overrides.audit).map_err(invalid)?;
        if let Some(c) = audit.command() {
            check_audit(c).map_err(|e| invalid(format!("audit: {e}")))?;
        }
        let upgrade = step(&self.dependencies.upgrade, &overrides.upgrade).map_err(invalid)?;
        if let Some(c) = upgrade.command() {
            check_upgrade(c).map_err(|e| invalid(format!("upgrade: {e}")))?;
        }
        let tree = match &overrides.tree {
            None | Some(TreeOverride::Enabled(true)) => self.dependencies.tree.clone(),
            Some(TreeOverride::Enabled(false)) => None,
            Some(TreeOverride::Run(t)) => {
                check_tree(self.language, t).map_err(|e| invalid(format!("tree: {e}")))?;
                Some(t.clone())
            }
        };
        let image = match &overrides.image {
            Some(i) => {
                check_image(i).map_err(|e| invalid(format!("image {e}")))?;
                i.clone()
            }
            None => self.sandbox.image.clone(),
        };
        Ok(ResolvedProfile {
            profile: match dbt {
                true => with_dbt_packages(self),
                false => self.clone(),
            },
            gate,
            edit_format,
            edit_stdin,
            fetch,
            fetch_hosts,
            audit,
            upgrade,
            tree,
            coverage,
            image,
        })
    }
}

fn reference_update(o: &GateOverrides) -> Result<Option<ReferenceUpdate>, String> {
    let Some(command) = &o.update_references else {
        return match o.reference_dirs.is_empty() {
            true => Ok(None),
            false => Err("gate.reference_dirs needs gate.update_references".into()),
        };
    };
    command
        .check_placeholders(&[Placeholder::Test], &[Placeholder::Test])
        .map_err(|e| format!("gate.update_references: {e}"))?;
    if o.reference_dirs.is_empty() {
        return Err("gate.update_references needs gate.reference_dirs".into());
    }
    for dir in &o.reference_dirs {
        check_repo_path(dir).map_err(|e| format!("gate.reference_dirs: {e}"))?;
    }
    Ok(Some(ReferenceUpdate {
        command: command.clone(),
        dirs: o
            .reference_dirs
            .iter()
            .map(|d| d.trim_end_matches('/').to_owned())
            .collect(),
    }))
}

fn harness(o: &GateOverrides) -> Result<Option<CustomHarness>, String> {
    let Some(failure) = &o.test_failure else {
        return match o.test_finished {
            Some(_) => Err("gate.test_finished needs gate.test_failure".into()),
            None => Ok(None),
        };
    };
    let groups = regex::Regex::new(failure)
        .map_err(|e| format!("gate.test_failure: {e}"))?
        .captures_len();
    if groups != 2 {
        return Err("gate.test_failure needs exactly one group: the test name".into());
    }
    if let Some(finished) = &o.test_finished {
        regex::Regex::new(finished).map_err(|e| format!("gate.test_finished: {e}"))?;
    }
    Ok(Some(CustomHarness {
        failure: failure.clone(),
        finished: o.test_finished.clone(),
    }))
}

/// A DNS name the proxy can match exactly: letters, digits, `-` and `.`.
fn plain_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with(['.', '-'])
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

fn step(default: &Option<CommandTemplate>, o: &Option<StepOverride>) -> Result<Step, String> {
    match (o, default) {
        (Some(StepOverride::Run(c)), _) => Ok(Step::Run(c.clone())),
        (Some(StepOverride::Enabled(false)), _) => Ok(Step::Skipped(SkipReason::DisabledByRepo)),
        (Some(StepOverride::Enabled(true)), _) => {
            Err("`true` is not a command; give the command or `false`".into())
        }
        (None, Some(c)) => Ok(Step::Run(c.clone())),
        (None, None) => Ok(Step::Skipped(SkipReason::NotInProfile)),
    }
}

impl ResolvedProfile {
    pub fn language(&self) -> Language {
        self.profile.language
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CoverageFormat, DbtTarget, Language, Profiles, TestOutput};

    fn python() -> Profile {
        Profiles::builtin()
            .unwrap()
            .get(Language::Python)
            .unwrap()
            .clone()
    }

    fn overrides(text: &str) -> ProfileOverrides {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn every_profile_upgrades_a_named_package_to_a_named_version() {
        // #501: the CVE job's upgrade. Provider and chart versions are
        // not packages with advisories the CVE lane reads.
        for language in Language::ALL.into_iter().filter(|l| !l.is_infrastructure()) {
            let r = Profiles::builtin()
                .unwrap()
                .get(language)
                .unwrap()
                .resolve(&ProfileOverrides::default())
                .unwrap();
            let c = r
                .upgrade
                .command()
                .unwrap_or_else(|| panic!("{language:?}"));
            assert!(
                c.uses(Placeholder::Package) && c.uses(Placeholder::Version),
                "{language:?}"
            );
        }
        let r = python()
            .resolve(&overrides(
                "upgrade = [\"pdm\", \"update\", \"{package}=={version}\"]\n",
            ))
            .unwrap();
        assert_eq!(
            r.upgrade
                .command()
                .unwrap()
                .render(&[
                    (Placeholder::Package, "requests"),
                    (Placeholder::Version, "2.32.4")
                ])
                .unwrap(),
            ["pdm", "update", "requests==2.32.4"]
        );
        let off = python().resolve(&overrides("upgrade = false\n")).unwrap();
        assert!(off.upgrade.command().is_none());
        let err = python()
            .resolve(&overrides("upgrade = [\"uv\", \"lock\", \"{package}\"]\n"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("upgrade") && err.contains("{version}"),
            "{err}"
        );
    }

    #[test]
    fn no_overrides_keeps_profile_defaults() {
        let r = python().resolve(&ProfileOverrides::default()).unwrap();
        assert_eq!(r.gate.test.argv(), ["python", "-m", "pytest"]);
        assert_eq!(
            r.gate.lint.command().unwrap().argv(),
            ["ruff", "check", "."]
        );
        assert_eq!(r.image, "aegis-sandbox-python");
        assert_eq!(
            r.coverage.as_ref().unwrap().format,
            CoverageFormat::Cobertura
        );
        assert_eq!(r.language(), Language::Python);
    }

    #[test]
    fn repo_commands_and_switches_win() {
        let r = python()
            .resolve(&overrides(
                r#"
                image = "registry.local/app-ci:3.12"
                fetch = ["pip", "install", "-r", "requirements.txt"]
                [gate]
                lint = ["make", "lint"]
                format = false
                coverage = false
                "#,
            ))
            .unwrap();
        assert_eq!(r.gate.lint.command().unwrap().argv(), ["make", "lint"]);
        assert_eq!(r.gate.format, Step::Skipped(SkipReason::DisabledByRepo));
        assert_eq!(r.gate.coverage, Step::Skipped(SkipReason::DisabledByRepo));
        assert_eq!(r.coverage, None);
        assert_eq!(r.image, "registry.local/app-ci:3.12");
        assert_eq!(r.fetch.command().unwrap().argv()[0], "pip");
    }

    #[test]
    fn repo_fetch_hosts_add_to_the_profiles() {
        let r = python()
            .resolve(&overrides(r#"fetch_hosts = ["github.com", "pypi.org"]"#))
            .unwrap();
        assert_eq!(
            r.fetch_hosts,
            ["pypi.org", "files.pythonhosted.org", "github.com"]
        );
        for bad in ["", "*.github.com", "github.com:443", "-x.org", "a b"] {
            let text = format!("fetch_hosts = [{bad:?}]");
            let err = python().resolve(&overrides(&text)).unwrap_err();
            assert!(err.to_string().contains("not a host name"), "{err}");
        }
    }

    #[test]
    fn a_stdin_formatter_needs_no_file_and_an_override_names_its_mode() {
        let rust = Profiles::builtin()
            .unwrap()
            .get(Language::Rust)
            .unwrap()
            .clone();
        let r = rust.resolve(&ProfileOverrides::default()).unwrap();
        assert!(r.edit_stdin);
        assert_eq!(
            r.edit_format.command().unwrap().argv(),
            ["rustfmt", "--edition", "2021", "--emit", "stdout"]
        );
        // A repo's own command takes `{file}` unless it says it reads stdin.
        let own = rust
            .resolve(&overrides(r#"edit_format = ["rustfmt", "{file}"]"#))
            .unwrap();
        assert!(!own.edit_stdin);
        let piped = rust
            .resolve(&overrides(
                r#"
                edit_format = ["rustfmt", "--edition", "2024", "--emit", "stdout"]
                edit_stdin = true
                "#,
            ))
            .unwrap();
        assert!(piped.edit_stdin);
        assert!(
            rust.resolve(&overrides(r#"edit_format = ["rustfmt"]"#))
                .is_err()
        );
    }

    #[test]
    fn reference_updates_need_a_test_regex_and_their_dirs() {
        let rust = Profiles::builtin()
            .unwrap()
            .get(Language::Rust)
            .unwrap()
            .clone();
        let r = rust
            .resolve(&overrides(
                r#"
                [gate]
                update_references = ["cargo", "test", "--test", "tests", "--", "--update", "{test}"]
                reference_dirs = ["tests/ref/"]
                "#,
            ))
            .unwrap();
        assert_eq!(r.gate.update_references.unwrap().dirs, ["tests/ref"]);
        assert_eq!(
            rust.resolve(&ProfileOverrides::default())
                .unwrap()
                .gate
                .update_references,
            None
        );
        for bad in [
            "[gate]\nupdate_references = [\"x\"]\nreference_dirs = [\"r\"]",
            "[gate]\nupdate_references = [\"x\", \"{test}\"]",
            "[gate]\nreference_dirs = [\"r\"]",
            "[gate]\nupdate_references = [\"x\", \"{test}\"]\nreference_dirs = [\"../r\"]",
        ] {
            assert!(rust.resolve(&overrides(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_custom_harness_is_read_on_top_of_libtest() {
        let rust = Profiles::builtin()
            .unwrap()
            .get(Language::Rust)
            .unwrap()
            .clone();
        let r = rust
            .resolve(&overrides(
                r#"
                [gate]
                test_failure = '^❌ (\S+) \('
                test_finished = '^\d+ passed, \d+ failed'
                "#,
            ))
            .unwrap();
        assert_eq!(r.gate.test_output, Some(TestOutput::Libtest));
        assert_eq!(r.gate.harness.unwrap().failure, r"^❌ (\S+) \(");
        for bad in [
            "[gate]\ntest_failure = '^❌ \\S+'",
            "[gate]\ntest_failure = '('",
            "[gate]\ntest_finished = 'x'",
        ] {
            assert!(rust.resolve(&overrides(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn steps_missing_from_profile_are_reported_as_skipped() {
        let mut p = python();
        p.gate.lint = None;
        let r = p.resolve(&ProfileOverrides::default()).unwrap();
        assert_eq!(r.gate.lint, Step::Skipped(SkipReason::NotInProfile));
    }

    #[test]
    fn audit_renders_lockfile_and_license_policy() {
        let r = python().resolve(&ProfileOverrides::default()).unwrap();
        let licenses = crate::default_licenses().join(",");
        let argv = r
            .audit
            .command()
            .unwrap()
            .render(&[
                (Placeholder::Lockfile, "uv.lock"),
                (Placeholder::Licenses, &licenses),
                (Placeholder::OsvConfig, "/aegis-audit/osv-scanner.toml"),
            ])
            .unwrap();
        assert_eq!(argv[..4], ["osv-scanner", "scan", "source", "--lockfile"]);
        assert_eq!(argv[4], "uv.lock");
        assert!(
            argv[5].starts_with("--licenses=0BSD,Apache-2.0,"),
            "{}",
            argv[5]
        );
        assert_eq!(argv[6], "--config=/aegis-audit/osv-scanner.toml");
        assert!(!r.profile.dependencies.audit_hosts.is_empty());

        let rust = Profiles::builtin()
            .unwrap()
            .get(Language::Rust)
            .unwrap()
            .clone();
        let r = rust.resolve(&ProfileOverrides::default()).unwrap();
        let argv = r
            .audit
            .command()
            .expect("Rust audits with cargo deny")
            .render(&[
                (Placeholder::LockfileDir, "fuzz"),
                (Placeholder::DenyConfig, "/aegis-audit/deny.toml"),
            ])
            .unwrap();
        assert_eq!(
            argv,
            [
                "cargo",
                "deny",
                "--locked",
                "--manifest-path",
                "fuzz/Cargo.toml",
                "--config",
                "/aegis-audit/deny.toml",
                "check"
            ]
        );
        assert!(
            r.profile
                .dependencies
                .audit_hosts
                .contains(&"github.com".to_owned())
        );
        let err = python()
            .resolve(&overrides("audit = [\"osv-scanner\", \"scan\"]\n"))
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("must contain `{lockfile}` or `{lockfile_dir}`"),
            "{err}"
        );
        let err = python()
            .resolve(&overrides(
                "audit = [\"tool\", \"{lockfile}\", \"{output}\"]\n",
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not allowed here"), "{err}");
    }

    #[test]
    fn java_resolves_its_tree_and_a_repo_can_replace_or_drop_it() {
        let java = Profiles::builtin()
            .unwrap()
            .get(Language::Java)
            .unwrap()
            .clone();
        let r = java.resolve(&ProfileOverrides::default()).unwrap();
        let tree = r.tree.unwrap();
        assert_eq!(tree.file, "maven-dependency-tree.txt");
        let argv = tree
            .command
            .render(&[(Placeholder::Output, "/aegis-tree/maven-dependency-tree.txt")])
            .unwrap();
        assert!(argv.contains(&"-DoutputFile=/aegis-tree/maven-dependency-tree.txt".to_owned()));

        let gradle = r#"
            [tree]
            file = "gradle-dependencies.txt"
            command = ["sh", "-c", "gradle -q dependencies > {output}"]
            on_change = ["*.versions.toml"]
        "#;
        let r = java.resolve(&overrides(gradle)).unwrap();
        assert_eq!(r.tree.unwrap().file, "gradle-dependencies.txt");
        assert_eq!(java.resolve(&overrides("tree = false")).unwrap().tree, None);
        assert!(
            java.resolve(&overrides("tree = true"))
                .unwrap()
                .tree
                .is_some()
        );
        assert!(
            python()
                .resolve(&ProfileOverrides::default())
                .unwrap()
                .tree
                .is_none()
        );

        let err = |text: &str| java.resolve(&overrides(text)).unwrap_err().to_string();
        assert!(err(&gradle.replace("gradle-dependencies", "deps")).contains("no reader"));
        assert!(err(&gradle.replace(" > {output}", "")).contains("must contain `{output}`"));
        assert!(err(&gradle.replace("\"*.versions.toml\"", "")).contains("on_change"));
    }

    #[test]
    fn a_repo_coverage_command_runs_where_the_profile_s_is_skipped() {
        let csharp = Profiles::builtin()
            .unwrap()
            .get(Language::CSharp)
            .unwrap()
            .clone();
        let default = csharp.resolve(&ProfileOverrides::default()).unwrap();
        assert_eq!(default.gate.coverage_skip.len(), 1);
        let own = overrides(
            "[gate]\ncoverage = [\"dotnet\", \"test\", \"--coverage\"]\n\
             [coverage]\nformat = \"cobertura\"\npath = \"TestResults/coverage.xml\"\n",
        );
        assert!(csharp.resolve(&own).unwrap().gate.coverage_skip.is_empty());
    }

    /// #235: an id that selects no test is told apart from a passing test,
    /// from what the runner prints when it exits 0 either way.
    #[test]
    fn a_reproduction_run_that_selects_no_test_is_seen() {
        let resolved = |language| {
            Profiles::builtin()
                .unwrap()
                .get(language)
                .unwrap()
                .resolve(&ProfileOverrides::default())
                .unwrap()
                .gate
        };
        let go = resolved(Language::Go);
        assert!(go.repro_ran_nothing(
            "ok  \texample.com/demo/textutil\t0.001s [no tests to run]\n\
             ok  \texample.com/demo/other\t(cached) [no tests to run]\n"
        ));
        assert!(!go.repro_ran_nothing(
            "ok  \texample.com/demo/other\t0.002s [no tests to run]\n\
             ok  \texample.com/demo/textutil\t0.001s\n"
        ));
        assert!(!go.repro_ran_nothing("ok  \texample.com/demo/textutil\t(cached)\n"));
        let csharp = resolved(Language::CSharp);
        assert!(csharp.repro_ran_nothing(
            "No test matches the given testcase filter `Nope` in /src/bin/Cart.Tests.dll\n"
        ));
        assert!(!csharp.repro_ran_nothing(
            "Passed!  - Failed:     0, Passed:     1, Skipped:     0, Total:     1\n"
        ));
        assert!(!csharp.repro_ran_nothing("Test run summary: Passed!\n  total: 1\n"));
        // Runners that fail on an empty selection need no pattern.
        assert!(!resolved(Language::Java).repro_ran_nothing(""));
        // A repo's own command may print differently.
        let own = overrides("[gate]\nrepro_test = [\"make\", \"test\", \"T={test}\"]\n");
        let go = Profiles::builtin()
            .unwrap()
            .get(Language::Go)
            .unwrap()
            .clone();
        assert!(go.resolve(&own).unwrap().gate.repro_ran.is_none());
        // ... unless the repo says how it reads (#648).
        let own = overrides(
            "[gate]\nrepro_test = [\"make\", \"test\", \"T={test}\"]\nrepro_ran = 'PASS '\n",
        );
        let gate = go.resolve(&own).unwrap().gate;
        assert!(gate.repro_ran_nothing("nothing\n"));
        assert!(!gate.repro_ran_nothing("PASS one\n"));
        let bad = overrides("[gate]\nrepro_test = [\"make\", \"T={test}\"]\nrepro_ran = '('\n");
        assert!(go.resolve(&bad).is_err());
        let skipped = overrides("[gate]\nrepro_test = false\nrepro_ran = 'PASS '\n");
        assert!(go.resolve(&skipped).is_err());
        let off = overrides("[gate]\nrepro_test = false\n");
        assert!(go.resolve(&off).unwrap().gate.repro_ran.is_none());
    }

    #[test]
    fn a_dbt_repo_has_a_manifest_command() {
        let python = Profiles::builtin()
            .unwrap()
            .get(Language::Python)
            .unwrap()
            .clone();
        let parse = "lint = [\"dbt\", \"parse\"]\n";
        let dbt = "test = [\"dbt\", \"build\"]\ntest_output = \"dbt\"\n";
        // The lint, `dbt parse`, unless the repo names its own.
        let gate = python
            .resolve(&overrides(&format!("[gate]\n{parse}{dbt}")))
            .unwrap()
            .gate;
        assert_eq!(gate.test_manifest, gate.lint.command().cloned());
        let own = format!("[gate]\n{parse}{dbt}test_manifest = [\"make\", \"manifest\"]\n");
        let gate = python.resolve(&overrides(&own)).unwrap().gate;
        assert_eq!(
            gate.test_manifest.map(|c| c.render(&[]).unwrap()),
            Some(vec!["make".to_owned(), "manifest".to_owned()])
        );
        // Neither: the gate could not see a data test change.
        let none = format!("[gate]\nlint = false\n{dbt}");
        assert!(python.resolve(&overrides(&none)).is_err());
        // Other repos have none.
        let plain = python.resolve(&ProfileOverrides::default()).unwrap().gate;
        assert!(plain.test_manifest.is_none());
    }

    #[test]
    fn a_dbt_repo_has_a_golden_master_unless_it_turns_it_off() {
        let python = Profiles::builtin()
            .unwrap()
            .get(Language::Python)
            .unwrap()
            .clone();
        let dbt = "[gate]\nlint = [\"dbt\", \"parse\"]\ntest = [\"dbt\", \"build\"]\n\
                   test_output = \"dbt\"\n";
        let golden = |toml: &str| {
            python
                .resolve(&overrides(toml))
                .map(|p| p.gate.golden_master)
        };
        assert!(golden(dbt).unwrap());
        assert!(!golden(&format!("{dbt}golden_master = false\n")).unwrap());
        assert!(
            !python
                .resolve(&ProfileOverrides::default())
                .unwrap()
                .gate
                .golden_master
        );
        // Only a dbt project has marts.
        assert!(golden("[gate]\ngolden_master = true\n").is_err());
    }

    #[test]
    fn a_dbt_repo_gets_the_gates_profile_on_duckdb_unless_it_names_postgres() {
        let python = Profiles::builtin()
            .unwrap()
            .get(Language::Python)
            .unwrap()
            .clone();
        let dbt = "[gate]\nlint = [\"dbt\", \"parse\"]\ntest = [\"dbt\", \"build\"]\n\
                   test_output = \"dbt\"\n";
        let target = |toml: &str| python.resolve(&overrides(toml)).map(|p| p.gate.dbt_target);
        assert_eq!(target(dbt).unwrap(), Some(DbtTarget::Duckdb));
        assert_eq!(
            target(&format!("{dbt}dbt_target = \"postgres\"\n")).unwrap(),
            Some(DbtTarget::Postgres)
        );
        assert_eq!(
            python
                .resolve(&ProfileOverrides::default())
                .unwrap()
                .gate
                .dbt_target,
            None
        );
        assert!(target("[gate]\ndbt_target = \"duckdb\"\n").is_err());
    }

    #[test]
    fn a_dbt_repo_fetches_its_packages_and_checks_their_lock() {
        let python = Profiles::builtin()
            .unwrap()
            .get(Language::Python)
            .unwrap()
            .clone();
        let dbt = "[gate]\nlint = [\"dbt\", \"parse\"]\ntest = [\"dbt\", \"build\"]\n\
                   test_output = \"dbt\"\n";
        let r = python.resolve(&overrides(dbt)).unwrap();
        let argv = r.fetch.command().unwrap().argv();
        assert_eq!(argv[..2], ["python", "-c"]);
        assert!(argv[2].contains("package-lock.yml") && argv[2].contains("invoke([\"deps\"])"));
        for host in DBT_FETCH_HOSTS {
            assert!(r.fetch_hosts.iter().any(|h| h == host), "{host}");
        }
        let deps = &r.profile.dependencies;
        assert!(deps.dirs.iter().any(|d| d == "dbt_packages"));
        assert!(deps.manifests.iter().any(|m| m == "packages.yml"));
        assert!(deps.manifests.iter().any(|m| m == "dependencies.yml"));
        assert!(deps.lockfiles.iter().any(|l| l == "package-lock.yml"));

        // The repo's own fetch wins, and still installs where the gate looks.
        let own = python
            .resolve(&overrides(&format!("fetch = [\"make\", \"deps\"]\n{dbt}")))
            .unwrap();
        assert_eq!(own.fetch.command().unwrap().argv(), ["make", "deps"]);
        assert!(
            own.profile
                .dependencies
                .dirs
                .iter()
                .any(|d| d == "dbt_packages")
        );
        let off = python
            .resolve(&overrides(&format!("fetch = false\n{dbt}")))
            .unwrap();
        assert_eq!(off.fetch, Step::Skipped(SkipReason::DisabledByRepo));

        // A Python repo that is not a dbt project keeps the profile's.
        let plain = python.resolve(&ProfileOverrides::default()).unwrap();
        assert_eq!(
            plain.fetch.command().unwrap().argv(),
            ["uv", "sync", "--frozen"]
        );
        assert_eq!(plain.profile, python);
    }

    #[test]
    fn coverage_override_needs_its_report() {
        let o = overrides("[gate]\ncoverage = [\"make\", \"cov\"]\n");
        assert!(
            python()
                .resolve(&o)
                .unwrap_err()
                .to_string()
                .contains("[coverage]")
        );
        let o = overrides(
            "[gate]\ncoverage = [\"make\", \"cov\"]\n[coverage]\nformat = \"lcov\"\npath = \"out/lcov.info\"\n",
        );
        assert_eq!(
            python().resolve(&o).unwrap().coverage.unwrap().path,
            "out/lcov.info"
        );
    }

    #[test]
    fn rejects_unsafe_or_meaningless_overrides() {
        let cases = [
            ("[gate]\ntest = false\n", "cannot be turned off"),
            ("[gate]\nlint = true\n", "not a command"),
            (
                "[gate]\nrepro_test = [\"pytest\"]\n",
                "must contain `{test}`",
            ),
            ("[gate]\nlint = [\"ruff\", \"{test}\"]\n", "not allowed"),
            ("edit_format = [\"black\"]\n", "must contain `{file}`"),
            (
                "edit_format = [\"black\"]\nedit_stdin = false\n",
                "must contain `{file}`",
            ),
            ("image = \" \"\n", "image must not contain whitespace"),
            (
                "image = \"--privileged\"\n",
                "image must not start with `-`",
            ),
            (
                "[gate]\ncoverage = [\"make\", \"cov\"]\n[coverage]\nformat = \"lcov\"\npath = \"../x\"\n",
                "must not contain `..`",
            ),
        ];
        for (text, needle) in cases {
            let err = python().resolve(&overrides(text)).unwrap_err().to_string();
            assert!(err.contains(needle), "{text}: {err}");
        }
        assert!(toml::from_str::<ProfileOverrides>("[gate]\ntypo = false\n").is_err());
        assert!(toml::from_str::<ProfileOverrides>("[gate]\nlint = []\n").is_err());
    }
}

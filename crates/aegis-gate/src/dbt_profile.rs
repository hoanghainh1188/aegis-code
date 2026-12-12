//! The `profiles.yml` the gate supplies to a dbt project (#764, ADR 0022
//! Decision 6): an offline CI target, DuckDB in the project's `target/` or
//! a PostgreSQL sidecar, in place of the repo's own, which may hold
//! warehouse credentials and is protected. `DBT_PROFILES_DIR` points every
//! command at it; dbt reads that before a `profiles.yml` in the working
//! directory, and an explicit `--profiles-dir` before both. The job's
//! other dbt commands, the agent's `run_tests` and the data-contract check
//! (#776), read the same file through [`DbtProfile`].

use std::path::{Path, PathBuf};

use aegis_lang::DbtTarget;

use crate::{GateError, GateRequest, Sandbox, git};

/// The gate's profile directory, under the work directory.
const DIR: &str = "dbt-profile";
/// Where the sandbox mounts it, read-only.
const MOUNT: &str = "/aegis-dbt";
/// The variable dbt reads its profile directory from.
pub(crate) const PROFILES_DIR_VAR: &str = "DBT_PROFILES_DIR";
/// The profile name when `dbt_project.yml` names none: dbt's own default.
const DEFAULT_PROFILE: &str = "default";

/// The gate's `profiles.yml`, written for a revision and the tree on top
/// of it, for a command the gate does not run (#776).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbtProfile {
    dir: PathBuf,
}

impl DbtProfile {
    /// Where a sandbox mounts the profile's directory, read-only.
    pub const MOUNT: &'static str = MOUNT;
    /// The variable dbt reads its profile directory from.
    pub const VAR: &'static str = PROFILES_DIR_VAR;

    /// Writes `dir/profiles.yml` for `target`, with a profile for the name
    /// in `dbt_project.yml` at `base` and the one in `tree`'s, so a patch
    /// that renames the profile does not leave the base without one. Only
    /// a project at the root of `tree` is read.
    pub fn write(
        tree: &Path,
        base: &str,
        target: DbtTarget,
        dir: &Path,
    ) -> Result<Self, GateError> {
        let on_base = git::show(tree, base, PROJECT)?;
        let on_tree = std::fs::read_to_string(tree.join(PROJECT)).ok();
        let names = names([on_base.as_deref(), on_tree.as_deref()]);
        std::fs::create_dir_all(dir).map_err(|e| GateError::io(dir, &e))?;
        let file = dir.join("profiles.yml");
        std::fs::write(&file, render(&names, target)).map_err(|e| GateError::io(&file, &e))?;
        let dir = dir.canonicalize().map_err(|e| GateError::io(dir, &e))?;
        Ok(Self { dir })
    }

    /// The directory holding `profiles.yml`.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The read-only mount of the directory in a sandbox.
    pub fn mount(&self) -> (PathBuf, String) {
        (self.dir.clone(), MOUNT.to_owned())
    }

    /// `DBT_PROFILES_DIR` for a command: the mount in a sandbox, the
    /// directory itself on the machine.
    pub fn env(&self, sandboxed: bool) -> (String, String) {
        let seen = match sandboxed {
            true => MOUNT.to_owned(),
            false => self.dir.display().to_string(),
        };
        (PROFILES_DIR_VAR.to_owned(), seen)
    }
}

/// `req` with the gate's `profiles.yml` written and every command pointed
/// at it, in every part's sandbox too; `None` for a repo that is not a dbt
/// project. Only a project at the repo root is read: one in a part's
/// directory gets a profile named after the root's `dbt_project.yml`, or
/// dbt's `default`.
pub(crate) fn supply<'a>(req: &GateRequest<'a>) -> Result<Option<GateRequest<'a>>, GateError> {
    let Some(target) = req.profile.gate.dbt_target else {
        return Ok(None);
    };
    let profile = DbtProfile::write(req.repo, req.base, target, &req.work_dir.join(DIR))?;
    let mut supplied = req.clone();
    let sandboxes = supplied
        .sandbox
        .iter_mut()
        .chain(supplied.parts.iter_mut().filter_map(|p| p.sandbox.as_mut()));
    point(sandboxes, &mut supplied.env, &profile);
    Ok(Some(supplied))
}

/// Mounts the profile in every sandbox and points `DBT_PROFILES_DIR` at
/// it, replacing one the run set.
fn point<'s>(
    sandboxes: impl Iterator<Item = &'s mut Sandbox>,
    env: &mut Vec<(String, String)>,
    profile: &DbtProfile,
) {
    let mut sandboxed = false;
    for sandbox in sandboxes {
        sandbox.mounts.push(profile.mount());
        sandboxed = true;
    }
    env.retain(|(k, _)| k != PROFILES_DIR_VAR);
    env.push(profile.env(sandboxed));
}

/// The dbt project file at the repo root.
const PROJECT: &str = "dbt_project.yml";

/// The profile names of the base's and the patch's `dbt_project.yml`, each
/// once, in that order; dbt's `default` when neither names one.
fn names(projects: [Option<&str>; 2]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in projects.into_iter().flatten().filter_map(profile_name) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        names.push(DEFAULT_PROFILE.to_owned());
    }
    names
}

/// The `profile:` of a `dbt_project.yml`, a top-level key with a plain
/// name; a templated or unusual one is not read.
fn profile_name(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.strip_prefix("profile:")?;
        let value = value.split(" #").next()?.trim().trim_matches(['\'', '"']);
        let valid = !value.is_empty()
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        valid.then(|| value.to_owned())
    })
}

/// One profile per name, each with a single `ci` target: no credentials,
/// nothing outside the sandbox. A name is quoted, so `true` or `123` stays
/// a string. PostgreSQL's connection comes from the `PG*` variables of the
/// sidecar's `test_env`; the defaults let `dbt parse` render it on a step
/// without the sidecar.
fn render(names: &[String], target: DbtTarget) -> String {
    let output = match target {
        DbtTarget::Duckdb => {
            "      type: duckdb\n      path: target/aegis_ci.duckdb\n      threads: 1\n"
        }
        DbtTarget::Postgres => {
            "      type: postgres\n\
             \x20     host: \"{{ env_var('PGHOST', 'localhost') }}\"\n\
             \x20     port: \"{{ env_var('PGPORT', '5432') | as_number }}\"\n\
             \x20     user: \"{{ env_var('PGUSER', 'postgres') }}\"\n\
             \x20     password: \"{{ env_var('PGPASSWORD', '') }}\"\n\
             \x20     dbname: \"{{ env_var('PGDATABASE', 'postgres') }}\"\n\
             \x20     schema: aegis_ci\n\
             \x20     threads: 4\n"
        }
    };
    let profiles: String = names
        .iter()
        .map(|name| format!("\"{name}\":\n  target: ci\n  outputs:\n    ci:\n{output}"))
        .collect();
    format!("# Written by the aegis gate (#764): an offline CI target only.\n{profiles}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Hardening;

    #[test]
    fn reads_the_projects_profile_name() {
        let shop = "name: shop\nversion: '1.0'\nprofile: 'shop' # the CI one\n";
        assert_eq!(profile_name(shop).as_deref(), Some("shop"));
        assert_eq!(
            profile_name("profile: \"jaffle_shop\"\n").as_deref(),
            Some("jaffle_shop")
        );
        // Nested keys and templated names are not the project's profile.
        let nested = "models:\n  profile: x\nprofile: \"{{ env_var('P') }}\"\n";
        assert_eq!(profile_name(nested), None);
    }

    #[test]
    fn names_the_base_and_the_patch_profile_once_each() {
        let base = "profile: shop\n";
        let renamed = "profile: warehouse\n";
        assert_eq!(names([Some(base), Some(base)]), ["shop"]);
        // A patch that renames the profile leaves the base one in place.
        assert_eq!(names([Some(base), Some(renamed)]), ["shop", "warehouse"]);
        assert_eq!(names([None, Some(renamed)]), ["warehouse"]);
        assert_eq!(names([None, Some("name: x\n")]), ["default"]);
    }

    #[test]
    fn renders_one_quoted_profile_per_name_with_an_offline_target() {
        let names = ["shop".to_owned(), "true".to_owned()];
        let duck = render(&names, DbtTarget::Duckdb);
        assert!(duck.contains("\"shop\":\n  target: ci\n"), "{duck}");
        assert!(duck.contains("\"true\":\n  target: ci\n"), "{duck}");
        assert_eq!(duck.matches("path: target/aegis_ci.duckdb").count(), 2);
        let pg = render(&names[..1], DbtTarget::Postgres);
        assert!(
            pg.contains("      type: postgres\n      host: \"{{ env_var('PGHOST'"),
            "{pg}"
        );
        assert!(pg.contains("as_number"), "{pg}");
        assert!(!pg.contains("password: secret"), "{pg}");
    }

    fn sandbox() -> Sandbox {
        Sandbox {
            docker: "docker".into(),
            image: "aegis-sandbox-dbt".into(),
            mounts: vec![],
            env: vec![],
            network: None,
            read_only_mounts: true,
            fixed_mounts: vec![],
            hardening: Hardening::default(),
        }
    }

    #[test]
    fn points_every_sandbox_at_the_mount_and_replaces_the_runs_own_dir() {
        let dir = Path::new("/work/dbt-profile");
        let profile = DbtProfile {
            dir: dir.to_path_buf(),
        };
        let (mut root, mut part) = (sandbox(), sandbox());
        let mut env = vec![
            (PROFILES_DIR_VAR.to_owned(), "/home/me/.dbt".to_owned()),
            ("TZ".to_owned(), "UTC".to_owned()),
        ];
        point([&mut root, &mut part].into_iter(), &mut env, &profile);
        for s in [&root, &part] {
            assert_eq!(s.mounts, [(dir.to_path_buf(), MOUNT.to_owned())]);
        }
        assert_eq!(
            env,
            [
                ("TZ".to_owned(), "UTC".to_owned()),
                (PROFILES_DIR_VAR.to_owned(), MOUNT.to_owned()),
            ]
        );
        // On the machine the variable names the directory itself.
        let mut env = vec![];
        point(std::iter::empty(), &mut env, &profile);
        assert_eq!(
            env,
            [(PROFILES_DIR_VAR.to_owned(), dir.display().to_string())]
        );
    }
}

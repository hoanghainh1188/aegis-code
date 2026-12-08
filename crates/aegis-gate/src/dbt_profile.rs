//! The `profiles.yml` the gate supplies to a dbt project (#764, ADR 0022
//! Decision 6): an offline CI target, DuckDB in the project's `target/` or
//! a PostgreSQL sidecar, in place of the repo's own, which may hold
//! warehouse credentials and is protected. `DBT_PROFILES_DIR` points every
//! command at it; dbt reads that before a `profiles.yml` in the working
//! directory, and an explicit `--profiles-dir` before both.

use std::path::Path;

use aegis_lang::DbtTarget;

use crate::{GateError, GateRequest};

/// The gate's profile directory, under the work directory.
const DIR: &str = "dbt-profile";
/// Where the sandbox mounts it, read-only.
const MOUNT: &str = "/aegis-dbt";
/// The variable dbt reads its profile directory from.
pub(crate) const PROFILES_DIR_VAR: &str = "DBT_PROFILES_DIR";
/// The profile name when `dbt_project.yml` names none: dbt's own default.
const DEFAULT_PROFILE: &str = "default";

/// `req` with the gate's `profiles.yml` written and every command pointed
/// at it; `None` for a repo that is not a dbt project.
pub(crate) fn supply<'a>(req: &GateRequest<'a>) -> Result<Option<GateRequest<'a>>, GateError> {
    let Some(target) = req.profile.gate.dbt_target else {
        return Ok(None);
    };
    let name = profile_name(req.repo).unwrap_or_else(|| DEFAULT_PROFILE.to_owned());
    let dir = req.work_dir.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| GateError::io(&dir, &e))?;
    let file = dir.join("profiles.yml");
    std::fs::write(&file, render(&name, target)).map_err(|e| GateError::io(&file, &e))?;
    let dir = dir.canonicalize().map_err(|e| GateError::io(&dir, &e))?;
    let mut supplied = req.clone();
    let seen = match supplied.sandbox.as_mut() {
        Some(sandbox) => {
            sandbox.mounts.push((dir, MOUNT.to_owned()));
            MOUNT.to_owned()
        }
        None => dir.display().to_string(),
    };
    supplied.env.retain(|(k, _)| k != PROFILES_DIR_VAR);
    supplied.env.push((PROFILES_DIR_VAR.to_owned(), seen));
    Ok(Some(supplied))
}

/// The `profile:` of the project's `dbt_project.yml`, a top-level key.
fn profile_name(repo: &Path) -> Option<String> {
    let text = std::fs::read_to_string(repo.join("dbt_project.yml")).ok()?;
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

/// One profile, `name`, with a single `ci` target: no credentials, nothing
/// outside the sandbox. PostgreSQL's connection comes from the `PG*`
/// variables of the sidecar's `test_env`; the defaults let `dbt parse`
/// render it on a step without the sidecar.
fn render(name: &str, target: DbtTarget) -> String {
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
    format!(
        "# Written by the aegis gate (#764): an offline CI target only.\n\
         {name}:\n  target: ci\n  outputs:\n    ci:\n{output}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory with `dbt_project.yml`; `label` keeps tests apart.
    fn project(label: &str, text: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("aegis-dbt-profile-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dbt_project.yml"), text).unwrap();
        dir
    }

    #[test]
    fn reads_the_projects_profile_name() {
        let shop = project(
            "shop",
            "name: shop\nversion: '1.0'\nprofile: 'shop' # the CI one\n",
        );
        assert_eq!(profile_name(&shop).as_deref(), Some("shop"));
        let quoted = project("quoted", "profile: \"jaffle_shop\"\n");
        assert_eq!(profile_name(&quoted).as_deref(), Some("jaffle_shop"));
        // Nested keys and templated names are not the project's profile.
        let nested = project(
            "nested",
            "models:\n  profile: x\nprofile: \"{{ env_var('P') }}\"\n",
        );
        assert_eq!(profile_name(&nested), None);
        assert_eq!(profile_name(Path::new("/nonexistent")), None);
        for dir in [shop, quoted, nested] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn renders_one_offline_target() {
        let duck = render("shop", DbtTarget::Duckdb);
        assert!(duck.contains("shop:\n  target: ci\n"), "{duck}");
        assert!(
            duck.contains("type: duckdb\n      path: target/aegis_ci.duckdb"),
            "{duck}"
        );
        let pg = render("shop", DbtTarget::Postgres);
        assert!(
            pg.contains("      type: postgres\n      host: \"{{ env_var('PGHOST'"),
            "{pg}"
        );
        assert!(pg.contains("as_number"), "{pg}");
        assert!(!pg.contains("password: secret"), "{pg}");
    }
}

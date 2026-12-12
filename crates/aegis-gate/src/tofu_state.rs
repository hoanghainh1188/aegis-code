//! The state the gate's OpenTofu plan runs against (#745, ADR 0021
//! Decision 5): a file on the gate's host, never in the tree. A repo may
//! not commit a state (it is protected and sensitive), yet the plan needs
//! one to see which changes replace or destroy a running resource.
//!
//! The gate copies the file into its own work directory, mounts that
//! directory read-only in its sandboxes and names the copy in
//! `AEGIS_TOFU_STATE`, which `aegis-tofu-check test` reads when no
//! `--state` is given. Only the gate's steps get it: the agent's tools read
//! the worktree alone, and the plan they print holds addresses, actions and
//! the attributes that force a replacement, never a value.

use std::path::{Path, PathBuf};

use crate::{GateError, GateRequest, Sandbox};

/// The gate's copy of the state, under the work directory.
const DIR: &str = "tofu-state";
const FILE: &str = "plan.tfstate";
/// Where a sandbox mounts the copy's directory, read-only.
const MOUNT: &str = "/aegis-tofu-state";
/// The variable `aegis-tofu-check` reads the state from.
pub(crate) const VAR: &str = "AEGIS_TOFU_STATE";

/// `req` with the state copied out of reach of the tree and every command
/// pointed at it; `None` when the request names no state.
pub(crate) fn supply<'a>(req: &GateRequest<'a>) -> Result<Option<GateRequest<'a>>, GateError> {
    let Some(source) = req.tofu_state else {
        return Ok(None);
    };
    check_source(source, req.repo)?;
    let dir = req.work_dir.join(DIR);
    let copy = copy(source, &dir)?;
    let mut supplied = req.clone();
    let sandboxes = supplied
        .sandbox
        .iter_mut()
        .chain(supplied.parts.iter_mut().filter_map(|p| p.sandbox.as_mut()));
    point(sandboxes, &mut supplied.env, &copy);
    Ok(Some(supplied))
}

/// Removes the gate's copy of the state once the gate is done: a job's
/// directory outlives the job, and production's state does not belong in
/// it. Nothing to remove is no error.
pub(crate) fn remove(work_dir: &Path) -> Result<(), GateError> {
    let dir = work_dir.join(DIR);
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(GateError::io(&dir, &e)),
        _ => Ok(()),
    }
}

/// A state is a file, and not one of the tree: there the agent could read
/// it and a patch could change it.
fn check_source(source: &Path, repo: &Path) -> Result<(), GateError> {
    let source = source
        .canonicalize()
        .map_err(|e| GateError::io(source, &e))?;
    if !source.is_file() {
        return Err(GateError::InvalidRequest(format!(
            "the OpenTofu state {} is not a file",
            source.display()
        )));
    }
    let repo = repo.canonicalize().map_err(|e| GateError::io(repo, &e))?;
    if source.starts_with(&repo) {
        return Err(GateError::InvalidRequest(
            "the OpenTofu state must live outside the repo, where the agent cannot read it".into(),
        ));
    }
    Ok(())
}

/// Copies `source` to `dir/plan.tfstate`, readable by its owner alone.
fn copy(source: &Path, dir: &Path) -> Result<PathBuf, GateError> {
    std::fs::create_dir_all(dir).map_err(|e| GateError::io(dir, &e))?;
    let file = dir.join(FILE);
    std::fs::copy(source, &file).map_err(|e| GateError::io(source, &e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| GateError::io(&file, &e))?;
    }
    file.canonicalize().map_err(|e| GateError::io(&file, &e))
}

/// Mounts the copy's directory in every sandbox and sets `AEGIS_TOFU_STATE`
/// to it, replacing one the run set: the mount in a sandbox, the file on
/// the machine.
fn point<'s>(
    sandboxes: impl Iterator<Item = &'s mut Sandbox>,
    env: &mut Vec<(String, String)>,
    copy: &Path,
) {
    let mut sandboxed = false;
    for sandbox in sandboxes {
        if let Some(dir) = copy.parent() {
            sandbox.mounts.push((dir.to_path_buf(), MOUNT.to_owned()));
        }
        sandboxed = true;
    }
    let seen = match sandboxed {
        true => format!("{MOUNT}/{FILE}"),
        false => copy.display().to_string(),
    };
    env.retain(|(k, _)| k != VAR);
    env.push((VAR.to_owned(), seen));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Hardening;

    /// A fresh directory of this test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("aegis-tofu-state-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sandbox() -> Sandbox {
        Sandbox {
            docker: "docker".into(),
            image: "aegis-sandbox-opentofu".into(),
            mounts: vec![],
            env: vec![],
            network: None,
            read_only_mounts: true,
            fixed_mounts: vec![],
            hardening: Hardening::default(),
        }
    }

    #[test]
    fn a_state_in_the_repo_is_refused() {
        let dir = scratch("refused");
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join("ci")).unwrap();
        std::fs::write(repo.join("ci/prod.tfstate"), "{}").unwrap();
        let err = check_source(&repo.join("ci/prod.tfstate"), &repo).unwrap_err();
        assert!(err.to_string().contains("outside the repo"), "{err}");
        assert!(check_source(&repo.join("ci"), &dir.join("x")).is_err());
        let outside = dir.join("prod.tfstate");
        std::fs::write(&outside, "{}").unwrap();
        check_source(&outside, &repo).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_copy_is_the_owner_s_alone() {
        let dir = scratch("copy");
        let source = dir.join("prod.tfstate");
        std::fs::write(&source, "{\"version\":4}").unwrap();
        let copy = copy(&source, &dir.join("work/tofu-state")).unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "{\"version\":4}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sandboxes_mount_the_copy_and_the_variable_names_it() {
        let copy = Path::new("/work/tofu-state/plan.tfstate");
        let mut sandboxes = [sandbox(), sandbox()];
        let mut env = vec![(VAR.to_owned(), "ci/prod.tfstate".to_owned())];
        point(sandboxes.iter_mut(), &mut env, copy);
        for s in &sandboxes {
            assert_eq!(
                s.mounts,
                [(PathBuf::from("/work/tofu-state"), MOUNT.to_owned())]
            );
        }
        assert_eq!(
            env,
            [(VAR.to_owned(), "/aegis-tofu-state/plan.tfstate".to_owned())]
        );

        let mut env = vec![];
        point(std::iter::empty(), &mut env, copy);
        assert_eq!(env, [(VAR.to_owned(), copy.display().to_string())]);
    }
}

//! Where a sandbox's containers run (#834). The gate asks a backend to
//! start a step's container, tell why it ended and remove it; the
//! [`Sandbox`] itself only says what the container is (image, mounts,
//! env, network, [`Hardening`](super::Hardening)). [`DockerCliBackend`],
//! the `docker` CLI against a daemon (local, DinD or remote), is the one
//! backend today; ADR 0023 weighs Kubernetes Pods as another.

use std::path::Path;
use std::process::Command;

use super::{Sandbox, WORKDIR};
use crate::GateError;
use crate::docker::{self, Called, READ_TIMEOUT};

/// Starts, inspects and removes a sandbox's containers. Each step runs in
/// a container of its own, named by the caller, and ends when the child
/// process [`Self::command`] gives ends; the caller times it out, cancels
/// it and reads its output as it would a step run on the host.
pub trait SandboxBackend: std::fmt::Debug + Send + Sync {
    /// The program (or service) named in errors.
    fn program(&self) -> &str;

    /// Fails when no container can be started at all (a stopped daemon),
    /// so that is an error of the gate and not every step failing.
    fn check(&self) -> Result<(), GateError>;

    /// The child process that runs `argv` in a new container `name` of
    /// `sandbox`, with `dir` as [`WORKDIR`]. `pass` names variables the
    /// container takes from the child's own environment, so their values
    /// (secrets) never appear on a command line. The container is kept
    /// after it ends, for [`Self::oom_killed`], until [`Self::remove`].
    fn command(
        &self,
        sandbox: &Sandbox,
        name: &str,
        argv: &[String],
        dir: &Path,
        pass: &[&str],
    ) -> Command;

    /// Whether the child exited with `code` because the container `name`
    /// never started (refused, no such image), not because of what it ran.
    fn never_started(&self, name: &str, code: i32) -> bool;

    /// Whether the kernel killed a process of the container `name` for
    /// going over its memory. False when it cannot be told.
    fn oom_killed(&self, name: &str) -> bool;

    /// Stops the container `name` if it still runs and removes it with its
    /// volumes. One already gone is not an error; the error says why one
    /// may still be there.
    fn remove(&self, name: &str) -> Result<(), String>;
}

/// `docker run` exits 125 when it cannot create or start the container.
const DOCKER_RUN_FAILED: i32 = 125;

/// The `docker` (or compatible) CLI, driven as a child process (ADR 0003
/// §6, #184): the gate runs off the async runtime, and a child gives it
/// the same timeout, cancel and log handling as a step run on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerCliBackend {
    pub program: String,
}

impl DockerCliBackend {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
        }
    }

    /// `docker run …` for `argv`. No `--rm`: whether the container ran out
    /// of memory is read after it ends.
    pub(crate) fn run_args(
        &self,
        sandbox: &Sandbox,
        name: &str,
        argv: &[String],
        dir: &Path,
        pass: &[&str],
    ) -> Vec<String> {
        let network = sandbox.network.as_deref().unwrap_or("none");
        let mut out = vec![
            self.program.clone(),
            "run".into(),
            "--name".into(),
            name.into(),
        ];
        out.extend(docker::owner_labels());
        out.extend(sandbox.hardening.args(network));
        out.extend([
            "--volume".into(),
            format!("{}:{WORKDIR}", dir.display()),
            "--workdir".into(),
            WORKDIR.into(),
        ]);
        // The tree's `.git` (a worktree's file naming its git directory,
        // or the directory itself) is read-only inside: a step that could
        // rewrite it would choose the config, and the filters, that git
        // runs on the host afterwards (#902).
        let dot_git = dir.join(".git");
        if std::fs::symlink_metadata(&dot_git).is_ok_and(|m| m.is_file() || m.is_dir()) {
            out.push("--volume".into());
            out.push(format!("{}:{WORKDIR}/.git:ro", dot_git.display()));
        }
        let mode = if sandbox.read_only_mounts { ":ro" } else { "" };
        for (host, inside) in &sandbox.mounts {
            out.push("--volume".into());
            out.push(format!("{}:{inside}{mode}", host.display()));
        }
        for (host, inside) in &sandbox.fixed_mounts {
            out.push("--volume".into());
            out.push(format!("{}:{inside}:ro", host.display()));
        }
        for (key, value) in &sandbox.env {
            out.push("--env".into());
            out.push(format!("{key}={value}"));
        }
        for key in pass {
            out.push("--env".into());
            out.push((*key).to_owned());
        }
        out.push(sandbox.image.clone());
        out.extend(argv.iter().cloned());
        out
    }

    /// The `docker` client with only [`CLIENT_ENV`](super::CLIENT_ENV)
    /// from this process: what it needs to reach the daemon, nothing for
    /// the container.
    pub(crate) fn client(&self) -> Command {
        docker::client(&self.program)
    }

    /// `docker <args>` within `limit` (#872); `None` when it could not
    /// start or did not end in time.
    fn ask(&self, args: &[&str], limit: std::time::Duration) -> Option<std::process::Output> {
        let mut command = self.client();
        command.args(args);
        match docker::call(command, limit, None) {
            Ok(Called::Exited(out)) => Some(out),
            _ => None,
        }
    }
}

impl SandboxBackend for DockerCliBackend {
    fn program(&self) -> &str {
        &self.program
    }

    fn check(&self) -> Result<(), GateError> {
        // The first use of this daemon in the process: what gone ones left
        // there goes (#873).
        crate::orphans::sweep_once(&self.program);
        let mut command = self.client();
        command.args(["version", "--format", "{{.Server.Version}}"]);
        let fail = |message: String| GateError::Spawn {
            program: self.program.clone(),
            message,
        };
        match docker::call(command, READ_TIMEOUT, None).map_err(|e| fail(e.to_string()))? {
            Called::Exited(out) if out.status.success() => Ok(()),
            Called::Exited(out) => Err(fail(format!(
                "the Docker daemon is not reachable: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))),
            Called::TimedOut | Called::Cancelled => Err(fail(format!(
                "the Docker daemon is not reachable: {}",
                docker::no_answer(READ_TIMEOUT)
            ))),
        }
    }

    fn command(
        &self,
        sandbox: &Sandbox,
        name: &str,
        argv: &[String],
        dir: &Path,
        pass: &[&str],
    ) -> Command {
        let args = self.run_args(sandbox, name, argv, dir, pass);
        let mut c = self.client();
        c.args(&args[1..]);
        c
    }

    /// A command of the container may exit 125 too: a container with a
    /// start time ran. No container, or one that cannot be inspected,
    /// never started (#487).
    fn never_started(&self, name: &str, code: i32) -> bool {
        if code != DOCKER_RUN_FAILED {
            return false;
        }
        match self.ask(
            &["inspect", "--format", "{{.State.StartedAt}}", name],
            READ_TIMEOUT,
        ) {
            Some(o) if o.status.success() => o.stdout.trim_ascii().starts_with(b"0001-01-01"),
            _ => true,
        }
    }

    /// The step's own exit code does not say so when the process killed
    /// is a child (`rustc` under `cargo` exits 101).
    fn oom_killed(&self, name: &str) -> bool {
        self.ask(
            &["inspect", "--format", "{{.State.OOMKilled}}", name],
            READ_TIMEOUT,
        )
        .is_some_and(|o| o.status.success() && o.stdout.trim_ascii() == b"true")
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        let mut command = self.client();
        command.args(["rm", "--force", "--volumes", name]);
        let out = match docker::call(command, READ_TIMEOUT, None) {
            Ok(Called::Exited(out)) => out,
            Ok(Called::TimedOut | Called::Cancelled) => {
                return Err(docker::no_answer(READ_TIMEOUT));
            }
            Err(e) => return Err(format!("cannot start `{}`: {e}", self.program)),
        };
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || stderr.contains("No such container") {
            Ok(())
        } else {
            Err(stderr.trim().to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_docker_runs_own_exit_code_can_mean_the_container_never_started() {
        // No such program: had the backend asked, it would say "never
        // started" for want of an answer.
        let docker = DockerCliBackend::new("/nonexistent/docker");
        assert!(!docker.never_started("n", 1), "a step's own failure");
        assert!(!docker.never_started("n", 0));
        assert!(docker.never_started("n", DOCKER_RUN_FAILED));
    }

    #[test]
    fn the_gate_can_hold_any_backend() {
        let backend: Box<dyn SandboxBackend> = Box::new(DockerCliBackend::new("podman"));
        assert_eq!(backend.program(), "podman");
        let sandbox = Sandbox {
            docker: "podman".into(),
            image: "aegis-sandbox-rust".into(),
            mounts: Vec::new(),
            env: Vec::new(),
            network: None,
            read_only_mounts: true,
            fixed_mounts: Vec::new(),
            hardening: super::super::Hardening::default(),
        };
        let command = backend.command(&sandbox, "n", &["true".into()], Path::new("/r"), &[]);
        assert_eq!(command.get_program(), "podman");
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(args[..3], ["run", "--name", "n"]);
        assert_eq!(args.last().map(|a| a.as_ref()), Some("true"));
    }
}

//! The `docker` CLI's own calls (#872): create a network, run or probe a
//! sidecar, inspect, stop, start, remove, read a log. Each has a deadline
//! and is killed past it: a daemon stuck under load, or a probe whose
//! service takes the connection and never answers, must not hold the gate
//! forever. A step's own command has its timeout in [`Runner`]; these are
//! the calls around it.
//!
//! The client gets only [`CLIENT_ENV`] from this process, wherever it is
//! called from: the egress proxy's calls once took all of it, provider
//! tokens included.
//!
//! [`Runner`]: crate::Runner

use std::io::{self, Read};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::GateError;
use crate::command::{CancelToken, PIPE_GRACE, POLL, kill, kill_group, own_group};
use crate::sandbox::CLIENT_ENV;
use crate::spawn::SpawnRetry;

/// A call that reads or removes: `inspect`, `logs`, `rm`, `version`.
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// A call that makes or changes something: `network create`, `run -d`,
/// `stop`, `start`. Under load the daemon took minutes for these (#326),
/// so they get more room than a read.
pub(crate) const CHANGE_TIMEOUT: Duration = Duration::from_secs(120);

/// The `docker` client with only [`CLIENT_ENV`] from this process: what
/// it needs to reach the daemon, nothing for a container.
pub(crate) fn client(program: &str) -> Command {
    let mut c = Command::new(program);
    c.env_clear()
        .envs(
            CLIENT_ENV
                .iter()
                .filter_map(|k| Some((*k, std::env::var_os(k)?))),
        )
        .stdin(Stdio::null());
    c
}

/// The label naming the process that made a container or network:
/// `<host name>:<pid>:<nonce>` (#873), the host name with the pid
/// namespace on Linux. The pid alone is not enough: the gate runs in a
/// container with pids of its own, on a daemon others use too. The nonce tells this process from an earlier one that had its
/// host name and pid, as a restarted Pod of a StatefulSet does.
pub const OWNER_LABEL: &str = "aegis.owner";

/// The label with when it was made, in seconds since the Unix epoch.
pub const CREATED_LABEL: &str = "aegis.created";

/// This process, as [`OWNER_LABEL`] names it.
pub(crate) fn owner() -> &'static str {
    static OWNER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    OWNER.get_or_init(|| {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!("{}:{}:{nonce}", host_and_pid_space(), std::process::id())
    })
}

/// The host name, and on Linux the pid namespace: two processes with the
/// same host name but their own pids (a container with the host's network
/// beside a process run on the host) must not take each other's pids for
/// their own (#873).
fn host_and_pid_space() -> String {
    let host = host_name();
    match pid_space() {
        Some(ns) => format!("{host}_ns{ns}"),
        None => host,
    }
}

/// The inode of this process's pid namespace, as `/proc/self/ns/pid`
/// names it (`pid:[4026531836]`).
fn pid_space() -> Option<u64> {
    let link = std::fs::read_link("/proc/self/ns/pid").ok()?;
    let link = link.to_str()?;
    link.strip_prefix("pid:[")?.strip_suffix(']')?.parse().ok()
}

/// The machine's (or the container's) host name, with anything a label
/// value of the proxy refuses replaced. `localhost` when it cannot be read.
pub(crate) fn host_name() -> String {
    let mut buf = [0u8; 256];
    #[cfg(unix)]
    // SAFETY: `buf` is valid for its whole length; gethostname writes at
    // most that many bytes, NUL included when it fits.
    let read = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    #[cfg(not(unix))]
    let read = false;
    let len = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    let name: String = String::from_utf8_lossy(&buf[..len])
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if read && !name.is_empty() {
        name
    } else {
        "localhost".to_owned()
    }
}

/// Now, in seconds since the Unix epoch.
pub(crate) fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `--label` flags for a container or network this process makes, so a
/// later process can tell it was left behind (#873).
pub(crate) fn owner_labels() -> Vec<String> {
    vec![
        "--label".to_owned(),
        format!("{OWNER_LABEL}={}", owner()),
        "--label".to_owned(),
        format!("{CREATED_LABEL}={}", now_s()),
    ]
}

/// How a call ended.
#[derive(Debug)]
pub(crate) enum Called {
    Exited(Output),
    /// Killed at its deadline.
    TimedOut,
    /// Killed because the run was cancelled.
    Cancelled,
}

/// Runs `command` to its end, or kills it (and what it started) at
/// `limit` or when `cancel` is set. The output is read as it comes, so a
/// chatty call cannot block on a full pipe.
pub(crate) fn call(
    mut command: Command,
    limit: Duration,
    cancel: Option<&CancelToken>,
) -> io::Result<Called> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    own_group(&mut command);
    let started = Instant::now();
    let mut child = command.spawn_retrying()?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                kill(&mut child);
                return Err(e);
            }
        }
        if cancel.is_some_and(CancelToken::is_cancelled) {
            kill(&mut child);
            return Ok(Called::Cancelled);
        }
        if started.elapsed() >= limit {
            kill(&mut child);
            return Ok(Called::TimedOut);
        }
        thread::sleep(POLL);
    };
    kill_group(&child);
    let deadline = Instant::now() + PIPE_GRACE;
    let read = |rx: mpsc::Receiver<Vec<u8>>| {
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_default()
    };
    Ok(Called::Exited(Output {
        status,
        stdout: read(stdout),
        stderr: read(stderr),
    }))
}

fn drain(stream: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut s) = stream {
            let _ = s.read_to_end(&mut out);
        }
        let _ = tx.send(out);
    });
    rx
}

/// What an error says of a call that did not end in time.
pub(crate) fn no_answer(limit: Duration) -> String {
    format!("no answer after {}s; the call was stopped", limit.as_secs())
}

/// `docker <args>` within `limit`: its trimmed stdout, or an error with
/// its stderr. The error names the program and the verb.
pub(crate) fn run(program: &str, args: &[&str], limit: Duration) -> Result<String, GateError> {
    let named = || format!("{program} {}", args.first().copied().unwrap_or(""));
    let mut command = client(program);
    command.args(args);
    match call(command, limit, None) {
        Err(e) => Err(GateError::Spawn {
            program: program.to_owned(),
            message: e.to_string(),
        }),
        Ok(Called::Exited(out)) if out.status.success() => {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        }
        Ok(Called::Exited(out)) => Err(GateError::Spawn {
            program: named(),
            message: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        }),
        Ok(Called::TimedOut | Called::Cancelled) => Err(GateError::Spawn {
            program: named(),
            message: no_answer(limit),
        }),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn script(name: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aegis-docker-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("docker");
        crate::exec_script::write_executable(&path, &format!("#!/bin/sh\n{body}\n"));
        path
    }

    /// A daemon that never answers holds the call only to its deadline,
    /// and nothing it started outlives it.
    #[test]
    fn a_call_that_hangs_is_stopped_at_its_deadline() {
        let docker = script("hang", "sleep 30");
        let started = Instant::now();
        let err = run(
            docker.to_str().unwrap(),
            &["inspect", "x"],
            Duration::from_millis(300),
        )
        .unwrap_err()
        .to_string();
        assert!(started.elapsed() < Duration::from_secs(5), "{err}");
        assert!(err.contains("inspect"), "{err}");
        assert!(err.contains("no answer"), "{err}");
    }

    #[test]
    fn a_cancelled_call_ends_at_once() {
        let docker = script("cancel", "sleep 30");
        let cancel = CancelToken::new();
        cancel.cancel();
        let started = Instant::now();
        let ended = call(
            client(docker.to_str().unwrap()),
            READ_TIMEOUT,
            Some(&cancel),
        )
        .unwrap();
        assert!(matches!(ended, Called::Cancelled), "{ended:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_call_returns_what_it_printed() {
        let docker = script("ok", "echo \"  out $1 \"; echo err >&2");
        let path = docker.to_str().unwrap();
        assert_eq!(run(path, &["ps"], READ_TIMEOUT).unwrap(), "out ps");
        let docker = script("fail", "echo 'no such thing' >&2; exit 1");
        let err = run(docker.to_str().unwrap(), &["rm", "x"], READ_TIMEOUT)
            .unwrap_err()
            .to_string();
        assert!(err.contains("rm`: no such thing"), "{err}");
    }

    /// Cargo sets `CARGO_*` in a test's environment: none of it, or any
    /// other variable of this process, reaches the client.
    #[test]
    fn the_client_gets_only_what_it_needs_to_reach_the_daemon() {
        let docker = script("env", "env");
        let printed = run(docker.to_str().unwrap(), &["env"], READ_TIMEOUT).unwrap();
        assert!(std::env::vars().any(|(k, _)| k.starts_with("CARGO")));
        for line in printed.lines() {
            let key = line.split('=').next().unwrap_or_default();
            assert!(
                CLIENT_ENV.contains(&key) || ["PWD", "SHLVL", "_", "OLDPWD"].contains(&key),
                "{key} reached the client"
            );
        }
    }
}

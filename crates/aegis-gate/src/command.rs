//! Runs one gate command: argv from the profile (no shell), a clean
//! environment, a time limit, and a cancel signal. Output goes to a log
//! file; the gate reads it back to summarize. On Unix the command gets its
//! own process group, so a timeout or cancel also stops what it started
//! (test binaries under `cargo test`, pytest workers).

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::GateError;
use crate::report::tail;
use crate::sandbox::{Sandbox, SandboxBackend, container_name};
use crate::spawn::SpawnRetry;

/// Variables a step gets from this process. Everything else, including
/// provider credentials, stays out; the caller adds what the repo needs.
pub const INHERITED_ENV: &[&str] = &["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"];

/// Set for every command the gate and `run_tests` run, after the run's own
/// environment so a repo cannot undo it (#738). A tool's telemetry has no
/// business in a gate step, and some write an id into the tree the patch
/// is taken from: dbt's `.user.yml` lands in the repo root with
/// `--profiles-dir .`. `DO_NOT_TRACK` is the convention many tools
/// honor, dbt among them.
pub const TELEMETRY_OFF: &[(&str, &str)] = &[
    ("DO_NOT_TRACK", "1"),
    ("DBT_SEND_ANONYMOUS_USAGE_STATS", "false"),
];

/// After the command exits, how long to wait for its output pipes to close
/// (a daemon it started may hold them open).
pub(crate) const PIPE_GRACE: Duration = Duration::from_secs(2);

pub(crate) const POLL: Duration = Duration::from_millis(50);

/// Output kept from the start of a command (#868).
pub(crate) const LOG_HEAD_BYTES: usize = 8 * 1024 * 1024;

/// Output kept from the end of a command, where the runners print their
/// summaries (#868). What lies between the head and the tail is dropped,
/// and [`TRUNCATED`] marks the place.
pub(crate) const LOG_TAIL_BYTES: usize = 24 * 1024 * 1024;

/// Starts the line the log gets where output was dropped.
pub(crate) const TRUNCATED: &str = "[aegis] output truncated:";

/// Whether a log lost part of its output to the cap, so the failures read
/// from it may be missing some.
pub(crate) fn truncated(log: &str) -> bool {
    log.lines().any(|l| l.starts_with(TRUNCATED))
}

/// Set from outside to stop the gate; checked between steps and while a
/// command runs.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    /// Killed by a signal.
    Signal,
    TimedOut,
    Cancelled,
    /// A process of the container went over its memory and the kernel
    /// killed it (#320); the limit, in MB.
    OutOfMemory {
        limit_mb: u64,
    },
}

impl Exit {
    pub fn success(self) -> bool {
        self == Self::Code(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    pub exit: Exit,
    pub duration: Duration,
    pub log: PathBuf,
}

/// What every command of one gate run shares.
#[derive(Debug, Clone)]
pub struct Runner {
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
    pub cancel: CancelToken,
    /// Run each command in a container instead of on the machine.
    pub sandbox: Option<Sandbox>,
}

fn spawn_copy(
    stream: Option<impl Read + Send + 'static>,
    log: Arc<Mutex<File>>,
) -> mpsc::Receiver<()> {
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        if let Some(s) = stream {
            copy_capped(s, LOG_HEAD_BYTES, LOG_TAIL_BYTES, |bytes| {
                if let Ok(mut f) = log.lock() {
                    let _ = f.write_all(bytes);
                }
            });
        }
        let _ = done.send(());
    });
    finished
}

/// Copies `stream` to `write`: its first `head` bytes as they come, and
/// its last `tail` bytes when it ends. When more came than both hold, a
/// [`TRUNCATED`] line stands where the rest was dropped. The runners print
/// what the gate reads (pytest's short summary, libtest's `test result:`)
/// at the end, so the end is kept rather than the middle (#868).
fn copy_capped(mut stream: impl Read, head: usize, tail: usize, mut write: impl FnMut(&[u8])) {
    let mut buf = [0u8; 8192];
    let mut written = 0usize;
    let mut end: VecDeque<u8> = VecDeque::new();
    let mut dropped = 0u64;
    while let Ok(n) = stream.read(&mut buf) {
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        let now = chunk.len().min(head - written);
        if now > 0 {
            write(&chunk[..now]);
            written += now;
        }
        end.extend(&chunk[now..]);
        if end.len() > tail {
            let over = end.len() - tail;
            end.drain(..over);
            dropped += over as u64;
        }
    }
    if dropped > 0 {
        write(format!("\n{TRUNCATED} {dropped} bytes dropped here\n").as_bytes());
    }
    let (a, b) = end.as_slices();
    write(a);
    write(b);
}

#[cfg(unix)]
pub(crate) fn own_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(not(unix))]
pub(crate) fn own_group(_: &mut Command) {}

/// Kills what is left of the command's process group (daemons, test
/// workers). The command itself has its own group, see [`own_group`].
pub(crate) fn kill_group(child: &Child) {
    #[cfg(unix)]
    if let Ok(pgid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: killpg only sends a signal; `pgid` is the group the
        // command was started in, which holds no process of the gate.
        unsafe {
            libc::killpg(pgid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = child;
}

pub(crate) fn kill(child: &mut Child) {
    kill_group(child);
    let _ = child.kill();
    let _ = child.wait();
}

/// What the agent and the log are told when the kernel killed a process
/// of the container for going over its memory, so the agent can tell the
/// limit from a bug of its patch.
pub fn out_of_memory(limit_mb: u64) -> String {
    format!(
        "out of memory: a process went over the container's limit of {limit_mb} MB and \
         was killed"
    )
}

fn exit_of(status: ExitStatus) -> Exit {
    status.code().map_or(Exit::Signal, Exit::Code)
}

impl Runner {
    /// The environment each command gets: the run's own, then
    /// [`TELEMETRY_OFF`].
    fn command_env(&self) -> Vec<(String, String)> {
        self.env
            .iter()
            .cloned()
            .chain(
                TELEMETRY_OFF
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
            )
            .collect()
    }

    /// Runs `argv` in `dir` with `extra` added to the environment, writing
    /// its output to `log`.
    pub fn run(
        &self,
        argv: &[String],
        dir: &Path,
        log: &Path,
        extra: &[(&str, &str)],
    ) -> Result<Ran, GateError> {
        self.run_with_secrets(argv, dir, log, extra, &[])
    }

    /// [`Self::run`], with `secrets` added to this command's environment
    /// only. In a container they pass by name through the `docker`
    /// client's environment, never on a command line or in the log.
    pub(crate) fn run_with_secrets(
        &self,
        argv: &[String],
        dir: &Path,
        log: &Path,
        extra: &[(&str, &str)],
        secrets: &[(&str, &str)],
    ) -> Result<Ran, GateError> {
        let started = Instant::now();
        let file = File::create(log).map_err(|e| GateError::io(log, &e))?;
        let file = Arc::new(Mutex::new(file));
        if let Ok(mut f) = file.lock() {
            let _ = writeln!(f, "$ {}", argv.join(" "));
        }
        let container = self
            .sandbox
            .as_ref()
            .map(|s| (s, s.backend(), container_name()));
        let mut command = match &container {
            // The container gets the request's env; the backend's client
            // only what it needs. Its own /tmp replaces `extra`.
            Some((sandbox, backend, name)) => {
                let mut inner = Sandbox::clone(sandbox);
                inner.env.extend(self.command_env());
                let names: Vec<&str> = secrets.iter().map(|(k, _)| *k).collect();
                let mut c = backend.command(&inner, name, argv, dir, &names);
                c.envs(secrets.iter().copied());
                c
            }
            None => {
                let mut c = Command::new(&argv[0]);
                c.args(&argv[1..])
                    .env_clear()
                    .envs(
                        INHERITED_ENV
                            .iter()
                            .filter_map(|k| Some((*k, std::env::var_os(k)?))),
                    )
                    .envs(self.env.iter().cloned())
                    .envs(extra.iter().copied())
                    .envs(TELEMETRY_OFF.iter().copied())
                    .envs(secrets.iter().copied());
                c
            }
        };
        command.current_dir(dir).stdin(Stdio::null());
        // One pipe for stdout and stderr, so the log keeps the order the
        // command wrote in: cargo's `Running …` (stderr) before the test
        // binary's `test … FAILED` (stdout), which the failure parser needs.
        let (output, writer) = std::io::pipe().map_err(|e| GateError::io(log, &e))?;
        let writer_err = writer.try_clone().map_err(|e| GateError::io(log, &e))?;
        command.stdout(writer).stderr(writer_err);
        own_group(&mut command);
        let spawned = command.spawn_retrying();
        // Our ends of the pipe must close, or the reader never sees EOF.
        drop(command);
        let mut child = spawned.map_err(|e| GateError::Spawn {
            program: argv[0].clone(),
            message: e.to_string(),
        })?;
        let pipes = [spawn_copy(Some(output), Arc::clone(&file))];
        let exit = loop {
            match child.try_wait() {
                Ok(Some(status)) => break exit_of(status),
                Ok(None) => {}
                Err(e) => {
                    kill(&mut child);
                    return Err(GateError::io(log, &e));
                }
            }
            if self.cancel.is_cancelled() {
                kill(&mut child);
                break Exit::Cancelled;
            }
            if started.elapsed() >= self.timeout {
                kill(&mut child);
                break Exit::TimedOut;
            }
            thread::sleep(POLL);
        };
        // Nothing the command started may outlive it and touch the repo
        // during later steps; a container lives outside the process group.
        kill_group(&child);
        let mut exit = exit;
        // `docker run` could not start the container (#487): not a result
        // of the step. The base would "fail" the same way, so the step
        // would pass as a failure the base has too.
        let mut not_started = None;
        if let Some((sandbox, backend, name)) = &container {
            if let Exit::Code(code) = exit
                && backend.never_started(name, code)
            {
                not_started = Some(backend.program().to_owned());
            }
            // A step that succeeded stays a success: what it ran may have
            // let a child go (a test of memory limits). Timed out and
            // cancelled say why already.
            let failed = matches!(exit, Exit::Code(c) if c != 0) || exit == Exit::Signal;
            if failed && backend.oom_killed(name) {
                let limit_mb = sandbox.hardening.limits.memory_mb;
                exit = Exit::OutOfMemory { limit_mb };
                if let Ok(mut f) = file.lock() {
                    let _ = writeln!(f, "[aegis] {}", out_of_memory(limit_mb));
                }
            }
            if let Err(why) = backend.remove(name)
                && let Ok(mut f) = file.lock()
            {
                let _ = writeln!(f, "[aegis] could not remove container {name}: {why}");
            }
        }
        let deadline = Instant::now() + PIPE_GRACE;
        for pipe in pipes {
            let _ = pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
        if let Some(program) = not_started {
            return Err(GateError::Spawn {
                program,
                message: format!("the container did not start:\n{}", tail(log)),
            });
        }
        Ok(Ran {
            exit,
            duration: started.elapsed(),
            log: log.to_path_buf(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capped(input: &[u8], head: usize, tail: usize) -> Vec<u8> {
        let mut out = Vec::new();
        copy_capped(input, head, tail, |b| out.extend_from_slice(b));
        out
    }

    #[test]
    fn output_within_the_cap_is_kept_whole() {
        assert_eq!(capped(b"0123", 4, 4), b"0123");
        // Past the head, the rest comes from the tail, all of it.
        assert_eq!(capped(b"0123456789", 4, 6), b"0123456789");
        assert!(!truncated("0123456789"));
    }

    /// The runners print their summaries last: the end is kept, the
    /// middle dropped, and the log says so (#868).
    #[test]
    fn output_over_the_cap_keeps_its_start_and_its_end() {
        let out = capped(b"head-middle-tail", 5, 4);
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            format!("head-\n{TRUNCATED} 7 bytes dropped here\ntail")
        );
        assert!(truncated(&text));
    }

    fn runner(env: &[(&str, &str)]) -> Runner {
        Runner {
            env: env
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            timeout: Duration::from_secs(30),
            cancel: CancelToken::new(),
            sandbox: None,
        }
    }

    /// A tool's telemetry writes an id into the tree the patch is taken
    /// from: dbt's `.user.yml` with `--profiles-dir .` (#738).
    #[test]
    fn commands_run_with_telemetry_off() {
        let dir = std::env::temp_dir().join(format!("aegis-telemetry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("env.log");
        let argv: Vec<String> = [
            "sh",
            "-c",
            "echo dbt=$DBT_SEND_ANONYMOUS_USAGE_STATS dnt=$DO_NOT_TRACK",
        ]
        .map(str::to_owned)
        .to_vec();
        // A repo's own env cannot turn it back on.
        let ran = runner(&[("DBT_SEND_ANONYMOUS_USAGE_STATS", "true")])
            .run(&argv, &dir, &log, &[])
            .unwrap();
        let out = std::fs::read_to_string(&log).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ran.exit.success(), "{out}");
        assert!(out.contains("dbt=false dnt=1"), "{out}");
    }

    #[test]
    fn a_container_gets_telemetry_off_too() {
        let env = runner(&[("A", "1"), ("DO_NOT_TRACK", "0")]).command_env();
        assert_eq!(env.first(), Some(&("A".to_owned(), "1".to_owned())));
        let last = |k: &str| {
            env.iter()
                .rev()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(last("DO_NOT_TRACK").as_deref(), Some("1"));
        assert_eq!(
            last("DBT_SEND_ANONYMOUS_USAGE_STATS").as_deref(),
            Some("false")
        );
    }
}

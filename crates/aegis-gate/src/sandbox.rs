//! Gate steps in a container (design §6.1, §7; #5): each command runs in a
//! fresh container of the profile's image, with no network, no extra
//! capabilities, as the host user, and only the tree under check (`/work`)
//! and the profile's cache directories mounted. Nothing else of the host,
//! no `.env`, key or token, is visible. The patched and the base run never
//! share a container, so one cannot leave anything for the other except
//! through the build caches.
//!
//! Every container also has bounded memory, CPU and processes, and an
//! image it cannot write to except at the profile's `sandbox.writable`
//! directories and a small `/tmp` (#320): code of the patch may be hostile,
//! and one container must not take the machine, and the other jobs on it,
//! down. [`Hardening::args`] is the one place these flags are written; the
//! ACI's formatter and language server containers use it too.
//!
//! Containers are driven through the `docker` CLI, not the Docker API
//! (ADR 0003 §6, #184): the gate runs off the async runtime, and a child
//! process gives it the same timeout, cancel and log handling as a step
//! run on the host.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::Deserialize;

use crate::GateError;
use crate::spawn::SpawnRetry;

/// Where the tree under check is mounted.
pub const WORKDIR: &str = "/work";

/// Variables the `docker` client itself may need from this process (to
/// find the daemon); none of them reach the container.
pub const CLIENT_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_CONFIG",
    "DOCKER_CERT_PATH",
    "DOCKER_TLS_VERIFY",
];

/// What one sandbox container may use (#320), the run's `[run.sandbox_limits]`.
/// `/tmp` is memory: its size counts against `memory_mb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// RAM, with no swap on top.
    pub memory_mb: u64,
    pub cpus: u32,
    pub pids: u32,
    /// Size of the container's `/tmp`.
    pub tmp_mb: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_mb: 8192,
            cpus: 4,
            pids: 4096,
            tmp_mb: 1024,
        }
    }
}

/// How a container is locked down: the run's [`Limits`] with the profile's
/// own (`sandbox.memory_mb`, `sandbox.cpus`), and where the image may be
/// written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hardening {
    pub limits: Limits,
    /// Directories of the image the tools write to (`HOME`, a toolchain's
    /// lock files): each gets a volume of its own, filled from the image
    /// and removed with the container.
    pub writable: Vec<String>,
    /// Mount the image read-only. Off only for the Sonar scanner, whose
    /// image is not one of ours and which runs no code of the patch.
    pub read_only_rootfs: bool,
    /// The OCI runtime the daemon starts the container with (#519), the
    /// run's `[run] sandbox_runtime`: `runsc` (gVisor), `kata`, `sysbox`…
    /// `None` is the daemon's default (`runc`). Checked by
    /// [`check_runtime`].
    pub runtime: Option<String>,
}

/// A runtime name as the daemon's `runtimes` config names one: 1–64 of
/// `a-z`, `0-9`, `.`, `_`, `-`, starting with a letter or a digit, so it
/// can be neither empty nor read as another flag of `docker run`.
pub fn check_runtime(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "sandbox runtime `{name}`: 1-64 of a-z, 0-9, `.`, `_`, `-`, starting with a \
             letter or a digit (`runsc`, `kata`, `sysbox-runc`)"
        ))
    }
}

impl Default for Hardening {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            writable: Vec::new(),
            read_only_rootfs: true,
            runtime: None,
        }
    }
}

impl Hardening {
    /// `limits` with what `profile` sets in their place.
    pub fn new(limits: Limits, profile: &aegis_lang::Sandbox) -> Self {
        Self {
            limits: Limits {
                memory_mb: profile.memory_mb.unwrap_or(limits.memory_mb),
                cpus: profile.cpus.unwrap_or(limits.cpus),
                ..limits
            },
            writable: profile.writable.clone(),
            read_only_rootfs: true,
            runtime: None,
        }
    }

    /// This hardening on `runtime`, the run's `[run] sandbox_runtime`
    /// (#519); `None` keeps the daemon's default.
    pub fn with_runtime(self, runtime: Option<String>) -> Self {
        Self { runtime, ..self }
    }

    /// The flags of `docker run` that confine the container, on `network`
    /// (`none` but for the fetch step and the Sonar scanner), as the host
    /// user.
    pub fn args(&self, network: &str) -> Vec<String> {
        let l = &self.limits;
        let memory = format!("{}m", l.memory_mb);
        let mut out: Vec<String> = [
            "--network",
            network,
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--pids-limit",
            &l.pids.to_string(),
            "--memory",
            &memory,
            // Equal to `--memory`: no swap on top.
            "--memory-swap",
            &memory,
            "--cpus",
            &l.cpus.to_string(),
            "--user",
            &host_user(),
        ]
        .map(str::to_owned)
        .to_vec();
        if let Some(runtime) = &self.runtime {
            out.extend(["--runtime".to_owned(), runtime.clone()]);
        }
        if self.read_only_rootfs {
            out.extend([
                "--read-only".to_owned(),
                "--tmpfs".to_owned(),
                // `exec`: Docker's tmpfs is `noexec` by default, and test
                // binaries (`go test`) and native libraries (Maven's jansi)
                // run from /tmp.
                format!("/tmp:rw,exec,nosuid,nodev,size={}m", l.tmp_mb),
            ]);
            for dir in &self.writable {
                out.extend([
                    "--mount".to_owned(),
                    format!("type=volume,destination={dir}"),
                ]);
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    /// The `docker` (or compatible) program.
    pub docker: String,
    pub image: String,
    /// (host directory, path in the container): the profile's caches that
    /// live outside the tree (`/usr/local/cargo/registry`, uv's cache).
    pub mounts: Vec<(PathBuf, String)>,
    /// Set in the container (the profile's `sandbox.env`, the request's
    /// env); not passed to the `docker` client.
    pub env: Vec<(String, String)>,
    /// Docker network; `None` is `none`. Only the fetch step (#66) sets
    /// one, an internal network whose only way out is the egress proxy.
    pub network: Option<String>,
    /// Mount `mounts` read-only: gate steps read the caches the fetch step
    /// filled, they never change them (#66).
    pub read_only_mounts: bool,
    /// (host path, path in the container), mounted read-only in every
    /// container, the fetch step's included: what the deployment shares
    /// across repos and no job may change, such as an OpenTofu provider
    /// mirror and its CLI configuration (#760).
    pub fixed_mounts: Vec<(PathBuf, String)>,
    pub hardening: Hardening,
}

#[cfg(unix)]
fn host_user() -> String {
    // SAFETY: getuid and getgid cannot fail and touch no memory.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    format!("{uid}:{gid}")
}

#[cfg(not(unix))]
fn host_user() -> String {
    "1000:1000".to_owned()
}

/// A name no other run uses, to kill the container on timeout or cancel.
pub(crate) fn container_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "aegis-gate-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

impl Sandbox {
    /// `docker run …` for `argv` with `dir` as `/work`. `pass` names
    /// variables the container takes from the `docker` client's own
    /// environment, so their values (secrets) never appear on its command
    /// line. No `--rm`: whether the container ran out of memory is read
    /// after it ends ([`Self::oom_killed`]), then [`Self::remove`] removes it.
    pub(crate) fn wrap(
        &self,
        name: &str,
        argv: &[String],
        dir: &Path,
        pass: &[&str],
    ) -> Vec<String> {
        let network = self.network.as_deref().unwrap_or("none");
        let mut out = vec![
            self.docker.clone(),
            "run".into(),
            "--name".into(),
            name.into(),
        ];
        out.extend(self.hardening.args(network));
        out.extend([
            "--volume".into(),
            format!("{}:{WORKDIR}", dir.display()),
            "--workdir".into(),
            WORKDIR.into(),
        ]);
        let mode = if self.read_only_mounts { ":ro" } else { "" };
        for (host, inside) in &self.mounts {
            out.push("--volume".into());
            out.push(format!("{}:{inside}{mode}", host.display()));
        }
        for (host, inside) in &self.fixed_mounts {
            out.push("--volume".into());
            out.push(format!("{}:{inside}:ro", host.display()));
        }
        for (key, value) in &self.env {
            out.push("--env".into());
            out.push(format!("{key}={value}"));
        }
        for key in pass {
            out.push("--env".into());
            out.push((*key).to_owned());
        }
        out.push(self.image.clone());
        out.extend(argv.iter().cloned());
        out
    }

    /// The `docker` client with only [`CLIENT_ENV`] from this process.
    fn client(&self) -> Command {
        let mut c = Command::new(&self.docker);
        c.env_clear()
            .envs(
                CLIENT_ENV
                    .iter()
                    .filter_map(|k| Some((*k, std::env::var_os(k)?))),
            )
            .stdin(Stdio::null());
        c
    }

    /// Fails when the daemon cannot be reached, so a stopped daemon is an
    /// error of the gate and not every step failing with `docker run`'s
    /// exit code 125.
    pub fn check(&self) -> Result<(), GateError> {
        let out = self
            .client()
            .args(["version", "--format", "{{.Server.Version}}"])
            .output_retrying()
            .map_err(|e| GateError::Spawn {
                program: self.docker.clone(),
                message: e.to_string(),
            })?;
        if out.status.success() {
            return Ok(());
        }
        Err(GateError::Spawn {
            program: self.docker.clone(),
            message: format!(
                "the Docker daemon is not reachable: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        })
    }

    /// The text of `file` (a path under `dir`) as a container of this
    /// sandbox on its daemon reads it with `dir` mounted: what a remote
    /// execution host sees of this host's tree (#664). The container is
    /// removed after.
    pub fn read_mounted(&self, dir: &Path, file: &str) -> Result<String, GateError> {
        let name = container_name();
        let argv = self.wrap(
            &name,
            &["cat".into(), format!("{WORKDIR}/{file}")],
            dir,
            &[],
        );
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .env_clear()
            .envs(
                CLIENT_ENV
                    .iter()
                    .filter_map(|k| Some((*k, std::env::var_os(k)?))),
            )
            .stdin(Stdio::null())
            .output_retrying();
        let _ = self.remove(&name);
        let out = out.map_err(|e| GateError::Spawn {
            program: self.docker.clone(),
            message: e.to_string(),
        })?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(GateError::Spawn {
                program: self.docker.clone(),
                message: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            })
        }
    }

    /// Whether the kernel killed a process of the container for going over
    /// its memory: the step's own exit code does not say so when the
    /// process killed is a child (`rustc` under `cargo` exits 101). False
    /// when the container cannot be inspected.
    pub(crate) fn oom_killed(&self, name: &str) -> bool {
        self.client()
            .args(["inspect", "--format", "{{.State.OOMKilled}}", name])
            .output_retrying()
            .is_ok_and(|o| o.status.success() && o.stdout.trim_ascii() == b"true")
    }

    /// Whether the container never started (#487). `docker run` exits 125
    /// when it cannot create or start the container (the proxy refused it,
    /// no such image), and a command of the container may exit 125 too: a
    /// container with a start time ran. No container, or one that cannot
    /// be inspected, never started.
    pub(crate) fn never_started(&self, name: &str) -> bool {
        match self
            .client()
            .args(["inspect", "--format", "{{.State.StartedAt}}", name])
            .output_retrying()
        {
            Ok(o) if o.status.success() => o.stdout.trim_ascii().starts_with(b"0001-01-01"),
            _ => true,
        }
    }

    /// Stops the container if it still runs, and removes it with its
    /// volumes (the `writable` directories). A container that is already
    /// gone is not an error. The error says why one may still be there.
    pub(crate) fn remove(&self, name: &str) -> Result<(), String> {
        let out = self
            .client()
            .args(["rm", "--force", "--volumes", name])
            .stdout(Stdio::null())
            .output_retrying()
            .map_err(|e| format!("cannot start `{}`: {e}", self.docker))?;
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
    fn runs_without_network_capabilities_or_host_paths() {
        let sandbox = Sandbox {
            docker: "docker".into(),
            image: "aegis-sandbox-rust".into(),
            mounts: vec![(
                PathBuf::from("/state/cache/registry"),
                "/usr/local/cargo/registry".into(),
            )],
            env: vec![("GATE_X".into(), "1".into())],
            network: None,
            read_only_mounts: true,
            fixed_mounts: vec![],
            hardening: Hardening::default(),
        };
        let argv = sandbox.wrap(
            "n",
            &["cargo".into(), "test".into()],
            Path::new("/jobs/7/repo"),
            &["SONAR_TOKEN"],
        );
        let text = argv.join(" ");
        for expected in [
            "docker run --name n --network none --cap-drop ALL --security-opt no-new-privileges",
            "--volume /jobs/7/repo:/work --workdir /work",
            "--volume /state/cache/registry:/usr/local/cargo/registry:ro",
            "--env GATE_X=1 --env SONAR_TOKEN aegis-sandbox-rust cargo test",
        ] {
            assert!(text.contains(expected), "{text}");
        }
    }

    #[test]
    fn the_runtime_is_passed_only_when_one_is_set() {
        let default = Hardening::default().args("none").join(" ");
        assert!(!default.contains("--runtime"), "{default}");
        let gvisor = Hardening::default()
            .with_runtime(Some("runsc".into()))
            .args("none")
            .join(" ");
        assert!(
            gvisor.contains("--network none --cap-drop ALL")
                && gvisor.contains("--runtime runsc --read-only"),
            "{gvisor}"
        );
        let sandbox = Sandbox {
            docker: "docker".into(),
            image: "img".into(),
            mounts: vec![],
            env: vec![],
            network: None,
            read_only_mounts: true,
            fixed_mounts: vec![],
            hardening: Hardening::default().with_runtime(Some("kata".into())),
        };
        let argv = sandbox.wrap("n", &["true".into()], Path::new("/w"), &[]);
        let at = argv.iter().position(|a| a == "--runtime").unwrap();
        assert_eq!(argv[at + 1], "kata");
        assert!(
            at < argv.iter().position(|a| a == "img").unwrap(),
            "before the image"
        );
    }

    #[test]
    fn runtime_names_cannot_be_empty_flags_or_odd() {
        for ok in ["runc", "runsc", "kata", "sysbox-runc", "kata.qemu", "io_x2"] {
            assert!(check_runtime(ok).is_ok(), "{ok}");
        }
        let long = "r".repeat(65);
        for bad in [
            "",
            "-it",
            "--privileged",
            "Runsc",
            "runsc --privileged",
            "a/b",
            "ü",
            &long,
        ] {
            assert!(check_runtime(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_fetch_container_joins_its_network_and_may_write_the_caches() {
        let sandbox = Sandbox {
            docker: "docker".into(),
            image: "aegis-sandbox-rust".into(),
            mounts: vec![(PathBuf::from("/c"), "/usr/local/cargo/registry".into())],
            env: vec![],
            network: Some("aegis-fetch-1-0".into()),
            read_only_mounts: false,
            fixed_mounts: vec![],
            hardening: Hardening::default(),
        };
        let text = sandbox
            .wrap("n", &["cargo".into(), "fetch".into()], Path::new("/r"), &[])
            .join(" ");
        assert!(text.contains("--network aegis-fetch-1-0 "), "{text}");
        assert!(
            text.contains("--volume /c:/usr/local/cargo/registry "),
            "{text}"
        );
        assert!(!text.contains(":ro"), "{text}");
    }

    #[test]
    fn fixed_mounts_stay_read_only_even_where_the_caches_are_writable() {
        for writable in [false, true] {
            let sandbox = Sandbox {
                docker: "docker".into(),
                image: "aegis-sandbox-opentofu".into(),
                mounts: vec![(PathBuf::from("/c"), "/aegis-tofu-plugins".into())],
                env: vec![],
                network: None,
                read_only_mounts: !writable,
                fixed_mounts: vec![(PathBuf::from("/srv/mirror"), "/srv/mirror".into())],
                hardening: Hardening::default(),
            };
            let text = sandbox
                .wrap("n", &["tofu".into(), "init".into()], Path::new("/r"), &[])
                .join(" ");
            assert!(
                text.contains("--volume /srv/mirror:/srv/mirror:ro "),
                "{text}"
            );
            let cache = if writable {
                "--volume /c:/aegis-tofu-plugins "
            } else {
                "--volume /c:/aegis-tofu-plugins:ro "
            };
            assert!(text.contains(cache), "{text}");
        }
    }

    #[test]
    fn limits_processes_and_runs_as_the_host_user() {
        let sandbox = fake_sandbox("docker");
        let argv = sandbox.wrap("n", &["true".into()], Path::new("/r"), &[]);
        let text = argv.join(" ");
        assert!(text.contains("--pids-limit 4096"), "{text}");
        assert!(text.contains(&format!("--user {}", host_user())), "{text}");
        assert!(!text.contains("--privileged"), "{text}");
        // Nothing of the host but the tree and the caches.
        let volumes = argv.iter().filter(|a| *a == "--volume").count();
        assert_eq!(volumes, 1 + sandbox.mounts.len(), "{text}");
    }

    #[test]
    fn bounds_memory_cpu_and_processes_with_no_swap() {
        let text = fake_sandbox("docker")
            .wrap("n", &["true".into()], Path::new("/r"), &[])
            .join(" ");
        assert!(
            text.contains("--memory 8192m --memory-swap 8192m --cpus 4"),
            "{text}"
        );
        // Removed after its memory is read (`oom_killed`), not on exit.
        assert!(!text.contains("--rm"), "{text}");
    }

    #[test]
    fn the_image_is_read_only_but_tmp_and_the_profiles_writable_dirs() {
        let mut sandbox = fake_sandbox("docker");
        sandbox.hardening.writable = vec!["/home/aegis".into(), "/usr/local/cargo".into()];
        let text = sandbox
            .wrap("n", &["true".into()], Path::new("/r"), &[])
            .join(" ");
        for expected in [
            "--read-only --tmpfs /tmp:rw,exec,nosuid,nodev,size=1024m",
            "--mount type=volume,destination=/home/aegis",
            "--mount type=volume,destination=/usr/local/cargo",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        // The flags come before the image: none of them reaches the command.
        let image = text.find(" img ").unwrap();
        assert!(text.rfind("--").unwrap() < image, "{text}");
    }

    #[test]
    fn a_profile_sets_its_own_memory_and_cpus_over_the_runs() {
        let profile = aegis_lang::Sandbox {
            image: "img".into(),
            cache_dirs: vec![],
            writable: vec!["/home/aegis".into()],
            memory_mb: Some(12_288),
            cpus: None,
        };
        let run = Limits {
            memory_mb: 4096,
            cpus: 2,
            pids: 512,
            tmp_mb: 256,
        };
        let h = Hardening::new(run, &profile);
        assert_eq!(
            h.limits,
            Limits {
                memory_mb: 12_288,
                ..run
            }
        );
        assert_eq!(h.writable, ["/home/aegis"]);
        let text = h.args("none").join(" ");
        assert!(text.contains("--pids-limit 512"), "{text}");
        assert!(text.contains("size=256m"), "{text}");
    }

    #[test]
    fn a_writable_image_has_no_read_only_flags() {
        let h = Hardening {
            writable: vec!["/home/aegis".into()],
            read_only_rootfs: false,
            ..Hardening::default()
        };
        let text = h.args("sonar").join(" ");
        assert!(!text.contains("--read-only"), "{text}");
        assert!(!text.contains("--tmpfs"), "{text}");
        assert!(!text.contains("--mount"), "{text}");
        // Still bounded and confined.
        assert!(text.contains("--network sonar --cap-drop ALL"), "{text}");
        assert!(text.contains("--memory 8192m"), "{text}");
    }

    #[test]
    fn secret_values_never_reach_the_command_line() {
        let sandbox = fake_sandbox("docker");
        let text = sandbox
            .wrap("n", &["true".into()], Path::new("/r"), &["SONAR_TOKEN"])
            .join(" ");
        assert!(text.contains("--env SONAR_TOKEN "), "{text}");
        assert!(!text.contains("SONAR_TOKEN="), "{text}");
    }

    fn fake_sandbox(docker: &str) -> Sandbox {
        Sandbox {
            docker: docker.into(),
            image: "img".into(),
            mounts: vec![],
            env: vec![],
            network: None,
            read_only_mounts: true,
            fixed_mounts: vec![],
            hardening: Hardening::default(),
        }
    }

    /// A `docker` that writes `stderr` and exits with `code`.
    #[cfg(unix)]
    fn fake_docker(name: &str, stderr: &str, code: i32) -> PathBuf {
        fake_docker_out(name, "", stderr, code)
    }

    /// A `docker` that writes `stdout` and `stderr` and exits with `code`.
    #[cfg(unix)]
    fn fake_docker_out(name: &str, stdout: &str, stderr: &str, code: i32) -> PathBuf {
        fake_script(
            name,
            &format!("printf '{stdout}'\necho '{stderr}' >&2\nexit {code}"),
        )
    }

    /// A `docker` that runs `script`.
    #[cfg(unix)]
    fn fake_script(name: &str, script: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aegis-fake-docker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        crate::exec_script::write_executable(&path, &format!("#!/bin/sh\n{script}\n"));
        path
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_daemon_is_an_error_that_says_so() {
        let docker = fake_docker(
            "down",
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock",
            1,
        );
        let err = fake_sandbox(docker.to_str().unwrap()).check().unwrap_err();
        let text = err.to_string();
        assert!(text.contains("daemon is not reachable"), "{text}");
        assert!(text.contains("Cannot connect"), "{text}");
        let up = fake_docker("up", "", 0);
        fake_sandbox(up.to_str().unwrap()).check().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_remove_that_fails_says_why_unless_the_container_is_gone() {
        let gone = fake_docker(
            "gone",
            "Error response from daemon: No such container: n",
            1,
        );
        fake_sandbox(gone.to_str().unwrap()).remove("n").unwrap();
        let down = fake_docker("rmdown", "Cannot connect to the Docker daemon", 1);
        let why = fake_sandbox(down.to_str().unwrap())
            .remove("n")
            .unwrap_err();
        assert!(why.contains("Cannot connect"), "{why}");
        let missing = fake_sandbox("/nonexistent/docker").remove("n").unwrap_err();
        assert!(missing.contains("cannot start"), "{missing}");
    }

    #[cfg(unix)]
    #[test]
    fn out_of_memory_is_what_docker_says_of_the_container() {
        let oom = fake_docker_out("oom", "true\\n", "", 0);
        assert!(fake_sandbox(oom.to_str().unwrap()).oom_killed("n"));
        let fine = fake_docker_out("fine", "false\\n", "", 0);
        assert!(!fake_sandbox(fine.to_str().unwrap()).oom_killed("n"));
        // Cannot tell: not out of memory.
        let gone = fake_docker("inspectgone", "No such container: n", 1);
        assert!(!fake_sandbox(gone.to_str().unwrap()).oom_killed("n"));
    }

    /// A `docker` whose `run` exits 125 with `stderr`; `inspect` answers
    /// the container's start time with `started`, or that there is no
    /// such container when it is empty.
    #[cfg(unix)]
    fn refusing_docker(name: &str, started: &str) -> PathBuf {
        let inspect = if started.is_empty() {
            "echo 'Error: No such object: n' >&2; exit 1".to_owned()
        } else {
            format!("case \"$3\" in *StartedAt*) echo '{started}';; *) echo false;; esac; exit 0")
        };
        let script = format!(
            "case \"$1\" in\n\
             run) echo 'docker: Error response from daemon: refused by aegis-docker-proxy' >&2; exit 125;;\n\
             inspect) {inspect};;\n\
             esac\nexit 0"
        );
        fake_script(name, &script)
    }

    #[cfg(unix)]
    fn runner(docker: &Path) -> crate::Runner {
        crate::Runner {
            env: vec![],
            timeout: std::time::Duration::from_secs(30),
            cancel: crate::CancelToken::new(),
            sandbox: Some(fake_sandbox(docker.to_str().unwrap())),
        }
    }

    /// #487: a container that never started (refused by the proxy, an
    /// image that is not there) is an error of the gate, not a step that
    /// failed with exit code 125, which the base would "fail" the same way.
    #[cfg(unix)]
    #[test]
    fn a_container_that_never_started_is_an_error() {
        let dir = std::env::temp_dir().join(format!("aegis-never-started-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("step.log");

        let refused = refusing_docker("refused", "");
        let err = runner(&refused)
            .run(&["true".into()], &dir, &log, &[])
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("did not start"), "{text}");
        assert!(text.contains("refused by aegis-docker-proxy"), "{text}");

        let created = refusing_docker("created", "0001-01-01T00:00:00Z");
        assert!(
            runner(&created)
                .run(&["true".into()], &dir, &log, &[])
                .is_err()
        );

        // The command itself exited 125: a result like any other.
        let ran = refusing_docker("ran", "2026-11-14T09:00:00.123Z");
        let out = runner(&ran).run(&["true".into()], &dir, &log, &[]).unwrap();
        assert_eq!(out.exit, crate::Exit::Code(125));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

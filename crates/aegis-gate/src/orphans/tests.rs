use super::*;
use std::path::PathBuf;
use std::process::Command;

/// A `docker` that prints the files `ps` and `nets` for the listings and
/// records every call in `calls`.
struct FakeDocker {
    dir: PathBuf,
}

impl FakeDocker {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("aegis-orphans-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = "#!/bin/sh\n\
            d=$(dirname \"$0\")\n\
            echo \"$*\" >> \"$d/calls\"\n\
            case \"$1 $2\" in\n\
            'ps '*) cat \"$d/ps\" 2>/dev/null; exit 0;;\n\
            'network ls') cat \"$d/nets\" 2>/dev/null; exit 0;;\n\
            esac\n\
            exit 0\n";
        crate::exec_script::write_executable(&dir.join("docker"), script);
        Self { dir }
    }

    fn docker(&self) -> String {
        self.dir.join("docker").display().to_string()
    }

    fn set(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    fn removed(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("rm ") || l.starts_with("network rm "))
            .map(|l| l.rsplit(' ').next().unwrap_or_default().to_owned())
            .collect()
    }
}

impl Drop for FakeDocker {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const NOW: u64 = 1_000_000;
const ME: &str = "worker-0:100:7";

fn line(name: &str, owner: &str, created: u64) -> String {
    format!("{name}\t{owner}\t{created}\n")
}

/// The pid of a process that has exited and been reaped.
fn dead_pid() -> u32 {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

/// A sidecar of a pid that is gone goes; one of a process that runs, or
/// of another host and young, stays (#873).
#[test]
fn what_a_gone_process_left_goes_and_nothing_else() {
    let fake = FakeDocker::new("sweep");
    let mut running = Command::new("sleep").arg("30").spawn().unwrap();
    let dead = dead_pid();
    let live = running.id();
    let young = NOW - 60;
    let old = NOW - ORPHAN_AGE.as_secs() - 1;
    fake.set(
        "ps",
        &[
            line(
                "aegis-sidecar-1-0-postgres",
                &format!("worker-0:{dead}:1"),
                young,
            ),
            line(
                "aegis-sidecar-2-0-postgres",
                &format!("worker-0:{live}:1"),
                young,
            ),
            line("aegis-sidecar-3-0-postgres", ME, old),
            // The process before us here had our pid.
            line("aegis-gate-100-4", "worker-0:100:6", young),
            line("aegis-sidecar-5-0-redis", "other-host:9:1", young),
            line("aegis-egress-6-0", "other-host:9:1", old),
            // Not a name aegis gives, labelled or not.
            line("postgres", &format!("worker-0:{dead}:1"), old),
            "aegis-sidecar-7-0-x\t\t\n".to_owned(),
        ]
        .concat(),
    );
    fake.set(
        "nets",
        &[
            line("aegis-sidecar-1-0", &format!("worker-0:{dead}:1"), young),
            line("aegis-fetch-5-0", "other-host:9:1", young),
        ]
        .concat(),
    );
    let swept = sweep(&fake.docker(), ME, NOW, pid_alive);
    let _ = running.kill();
    let _ = running.wait();
    assert_eq!(
        fake.removed(),
        [
            "aegis-sidecar-1-0-postgres",
            "aegis-gate-100-4",
            "aegis-egress-6-0",
            "aegis-sidecar-1-0",
        ],
        "{swept:?}"
    );
    assert_eq!(swept.removed.len(), 4);
    assert!(swept.failed.is_empty());
}

#[test]
fn a_listing_that_fails_removes_nothing() {
    let dir = std::env::temp_dir().join(format!("aegis-orphans-fail-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let docker = dir.join("docker");
    crate::exec_script::write_executable(&docker, "#!/bin/sh\necho refused >&2\nexit 1\n");
    let swept = sweep(docker.to_str().unwrap(), ME, NOW, |_| false);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(swept, Swept::default());
}

#[test]
fn a_process_is_alive_until_it_is_reaped() {
    assert!(pid_alive(std::process::id()));
    assert!(!pid_alive(dead_pid()));
    assert!(!pid_alive(0));
}

#[test]
fn this_process_is_named_by_host_pid_and_nonce() {
    let me = crate::docker::owner();
    let (host, pid) = host_and_pid(me).unwrap();
    assert_eq!(pid, std::process::id());
    assert!(!host.is_empty() && !host.contains(':'), "{me}");
    assert!(!left_behind(
        &Found {
            name: "aegis-gate-1-0".into(),
            owner: me.to_owned(),
            created_s: Some(0),
        },
        me,
        NOW,
        &|_| false,
    ));
}

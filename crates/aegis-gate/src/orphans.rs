//! Containers and networks a gone process left behind (#873).
//!
//! A gate run removes its sidecars, its egress proxy and their networks
//! when it ends. A process killed outright (SIGKILL, out of memory, a
//! restart on deploy) does not, and a sidecar such as PostgreSQL then runs
//! for ever on an internal network, holding memory, disk and one of the
//! daemon's subnets.
//!
//! Each of them carries [`OWNER_LABEL`] (`<host>:<pid>:<nonce>`) and
//! [`CREATED_LABEL`]. The first time a process that runs gates uses a
//! `docker` program (see [`sweep_orphans_on_first_use`]), it looks for
//! labelled ones and removes those that are surely left behind:
//!
//! - made on this host by a pid that no longer runs, or by an earlier
//!   process with this process's own pid (a restarted container);
//! - made anywhere more than [`ORPHAN_AGE`] ago. A process of another
//!   host (another container on the same daemon) cannot be checked, and a
//!   redeploy starts on a new host name, so age is what tells.
//!
//! Its own are never touched, nor anything without the labels.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::docker::{self, CREATED_LABEL, OWNER_LABEL, READ_TIMEOUT};

/// How old a labelled container or network of another process must be to
/// be taken as left behind. A gate run ends long before; an ACI session
/// holding sidecars this long is not expected.
pub const ORPHAN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// What a sweep removed and failed to remove, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Swept {
    pub removed: Vec<String>,
    pub failed: Vec<String>,
}

/// One labelled container or network, as `docker ps` or `network ls`
/// prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    name: String,
    owner: String,
    created_s: Option<u64>,
}

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns on the sweep at each `docker` program's first use in this
/// process. The programs that run gates (the server, the CLI, the ACI)
/// call it as they start; a library user or a test that does not leaves
/// whatever its daemon holds alone.
pub fn sweep_orphans_on_first_use() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// Starts a sweep for `docker` in the background, once per program in
/// this process, when [`sweep_orphans_on_first_use`] was called: the gate
/// does not wait for it.
pub(crate) fn sweep_once(program: &str) {
    static DONE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let first = DONE
        .lock()
        .map(|mut done| done.insert(program.to_owned()))
        .unwrap_or(false);
    if !first {
        return;
    }
    let program = program.to_owned();
    std::thread::spawn(move || {
        sweep_orphans(&program);
    });
}

/// Removes what gone processes left behind on `docker`'s daemon, and logs
/// what it did.
pub fn sweep_orphans(program: &str) -> Swept {
    let swept = sweep(program, docker::owner(), docker::now_s(), pid_alive);
    if !swept.removed.is_empty() {
        tracing::info!(docker = program, removed = ?swept.removed, "removed containers and networks left behind");
    }
    if !swept.failed.is_empty() {
        tracing::warn!(docker = program, failed = ?swept.failed, "could not remove containers or networks left behind");
    }
    swept
}

fn sweep(program: &str, me: &str, now_s: u64, alive: impl Fn(u32) -> bool) -> Swept {
    let mut swept = Swept::default();
    let format = format!(
        "{{{{.Names}}}}\t{{{{.Label \"{OWNER_LABEL}\"}}}}\t{{{{.Label \"{CREATED_LABEL}\"}}}}"
    );
    let filter = format!("label={OWNER_LABEL}");
    let containers = list(
        program,
        &["ps", "--all", "--filter", &filter, "--format", &format],
    );
    let format = format.replace(".Names", ".Name");
    let networks = list(
        program,
        &["network", "ls", "--filter", &filter, "--format", &format],
    );
    let (containers, networks) = match (containers, networks) {
        (Ok(c), Ok(n)) => (c, n),
        (Err(e), _) | (_, Err(e)) => {
            tracing::warn!(docker = program, error = %e, "could not look for containers left behind");
            return swept;
        }
    };
    let gone = |f: &Found| left_behind(f, me, now_s, &alive);
    // Containers first: a network in use cannot be removed.
    for found in containers.iter().filter(|f| gone(f)) {
        let args = ["rm", "--force", "--volumes", found.name.as_str()];
        record(
            &mut swept,
            &found.name,
            docker::run(program, &args, READ_TIMEOUT),
        );
    }
    for found in networks.iter().filter(|f| gone(f)) {
        let args = ["network", "rm", found.name.as_str()];
        record(
            &mut swept,
            &found.name,
            docker::run(program, &args, READ_TIMEOUT),
        );
    }
    swept
}

fn record<T, E>(swept: &mut Swept, name: &str, result: Result<T, E>) {
    match result {
        Ok(_) => swept.removed.push(name.to_owned()),
        Err(_) => swept.failed.push(name.to_owned()),
    }
}

fn list(program: &str, args: &[&str]) -> Result<Vec<Found>, String> {
    let printed = docker::run(program, args, READ_TIMEOUT).map_err(|e| e.to_string())?;
    Ok(printed.lines().filter_map(parse).collect())
}

/// `<name>\t<owner>\t<created>`; only names aegis gives (`aegis-…`).
fn parse(line: &str) -> Option<Found> {
    let mut parts = line.trim().split('\t');
    let name = parts.next()?.trim();
    let owner = parts.next()?.trim();
    let created_s = parts.next().and_then(|c| c.trim().parse().ok());
    let plain = name.strip_prefix("aegis-").is_some_and(|rest| {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    });
    (plain && !owner.is_empty()).then(|| Found {
        name: name.to_owned(),
        owner: owner.to_owned(),
        created_s,
    })
}

/// Whether `found` was surely left behind by a process that is gone.
fn left_behind(found: &Found, me: &str, now_s: u64, alive: &impl Fn(u32) -> bool) -> bool {
    if found.owner == me {
        return false;
    }
    let (my_host, my_pid) = host_and_pid(me).unwrap_or_default();
    if let Some((host, pid)) = host_and_pid(&found.owner)
        && host == my_host
        // Our own pid with another nonce: the process before us here.
        && (pid == my_pid || !alive(pid))
    {
        return true;
    }
    found
        .created_s
        .is_some_and(|created| now_s.saturating_sub(created) > ORPHAN_AGE.as_secs())
}

/// The host name and pid of an owner, `<host>:<pid>:<nonce>`.
fn host_and_pid(owner: &str) -> Option<(&str, u32)> {
    let mut parts = owner.rsplitn(3, ':');
    let _nonce = parts.next()?;
    let pid = parts.next()?.parse().ok()?;
    let host = parts.next()?;
    Some((host, pid))
}

/// Whether a process `pid` runs on this host (in this pid namespace).
/// One that exists but is another user's runs too.
fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        if pid <= 0 {
            return false;
        }
        // SAFETY: signal 0 sends nothing; it only checks that `pid` exists.
        if unsafe { libc::kill(pid, 0) } == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

#[cfg(all(test, unix))]
mod tests;

//! The `TMPDIR` of the gate's commands on the machine (#743).
//!
//! A tool that listens on a Unix socket in `TMPDIR` (OpenTofu's and
//! Terraform's providers, any go-plugin) fails once the socket path passes
//! the platform's limit: 104 bytes on macOS, 108 on Linux. Under the job's
//! work dir the path grows with the state dir and the run id, so each gate
//! run gets one short directory of its own under `/tmp` instead, removed
//! when the run ends. It lasts for the whole run: a step may leave a marker
//! there for a later one (a flaky test's rerun).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::GateError;

/// One gate run's temporary directories, one per side.
pub(super) struct GateTmp {
    root: PathBuf,
}

impl GateTmp {
    /// A new directory, private to the gate's user, under the shortest
    /// temporary directory of the system.
    pub(super) fn create() -> Result<Self, GateError> {
        let parent = parent();
        let mut last = None;
        for _ in 0..16 {
            let root = parent.join(format!("aegis-{}", unique()));
            match private_dir(&root) {
                Ok(()) => {
                    for side in [Side::Patched, Side::Base] {
                        let dir = root.join(side.name());
                        private_dir(&dir).map_err(|e| GateError::io(&dir, &e))?;
                    }
                    return Ok(Self { root });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(GateError::io(&root, &e)),
            }
        }
        let e = last.unwrap_or_else(|| std::io::Error::other("no free name"));
        Err(GateError::io(&parent, &e))
    }

    /// The `TMPDIR` of one side; the patched repo and the base copy never
    /// share one.
    pub(super) fn dir(&self, side: Side) -> PathBuf {
        self.root.join(side.name())
    }
}

impl Drop for GateTmp {
    fn drop(&mut self) {
        // A command may leave read-only files; best effort, like any tmp.
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Side {
    Patched,
    Base,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Patched => "p",
            Side::Base => "b",
        }
    }
}

/// `/tmp` where it exists: macOS's per-user `TMPDIR` alone is ~50 bytes.
fn parent() -> PathBuf {
    let tmp = Path::new("/tmp");
    if cfg!(unix) && tmp.is_dir() {
        tmp.to_path_buf()
    } else {
        std::env::temp_dir()
    }
}

/// Eight hex digits from the process, the clock and a counter; `create`
/// tries again if the name is taken.
fn unique() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
        .unwrap_or(0);
    let mixed = nanos
        ^ std::process::id().rotate_left(16)
        ^ NEXT
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9e37_79b9);
    format!("{mixed:08x}")
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_side_has_a_short_private_dir_removed_with_the_run() {
        let tmp = GateTmp::create().unwrap();
        let (patched, base) = (tmp.dir(Side::Patched), tmp.dir(Side::Base));
        assert_ne!(patched, base);
        for dir in [&patched, &base] {
            assert!(dir.is_dir(), "{}", dir.display());
            // `/tmp/aegis-xxxxxxxx/p`: room for a socket name after it.
            assert!(dir.as_os_str().len() <= 40, "{}", dir.display());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(dir).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o700, "{}", dir.display());
            }
        }
        std::fs::write(patched.join("left"), "x").unwrap();
        drop(tmp);
        assert!(!patched.exists() && !base.exists());
    }

    #[test]
    fn two_runs_never_share_a_dir() {
        let (a, b) = (GateTmp::create().unwrap(), GateTmp::create().unwrap());
        assert_ne!(a.dir(Side::Patched), b.dir(Side::Patched));
    }
}

//! Starting a program that may still be held open for writing (#748).
//!
//! The server and the CLI run many jobs and gate commands at once. When one
//! thread writes an executable (the remote execution host's `docker`
//! wrapper, an executable file of the base tree) while another forks, the
//! child holds the write descriptor until it execs; an `execve` of the file
//! in that window fails on Linux with `ETXTBSY` ("Text file busy"). The
//! window is short, so a start that fails that way is tried again, as Cargo
//! and rustup do.

use std::io;
use std::process::{Child, Command, ExitStatus, Output};
use std::time::Duration;

/// How many times a start is tried in all, and the pause after the first
/// failed one; the pause doubles up to [`MAX_PAUSE`]: about 1.5 s in all.
const ATTEMPTS: u32 = 20;
const FIRST_PAUSE: Duration = Duration::from_millis(1);
const MAX_PAUSE: Duration = Duration::from_millis(100);

/// Runs `start` again while it fails with `ETXTBSY`, a bounded number of
/// times; any other result is returned as it is.
pub fn retry_busy<T>(mut start: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut pause = FIRST_PAUSE;
    let mut attempt = 1;
    loop {
        match start() {
            Err(e) if is_busy(&e) && attempt < ATTEMPTS => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(MAX_PAUSE);
                attempt += 1;
            }
            other => return other,
        }
    }
}

fn is_busy(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::ETXTBSY)
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

/// [`Command::spawn`], [`Command::output`] and [`Command::status`], tried
/// again on `ETXTBSY`.
pub trait SpawnRetry {
    fn spawn_retrying(&mut self) -> io::Result<Child>;
    fn output_retrying(&mut self) -> io::Result<Output>;
    fn status_retrying(&mut self) -> io::Result<ExitStatus>;
}

impl SpawnRetry for Command {
    fn spawn_retrying(&mut self) -> io::Result<Child> {
        retry_busy(|| self.spawn())
    }

    fn output_retrying(&mut self) -> io::Result<Output> {
        retry_busy(|| self.output())
    }

    fn status_retrying(&mut self) -> io::Result<ExitStatus> {
        retry_busy(|| self.status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn busy() -> io::Error {
        io::Error::from_raw_os_error(libc::ETXTBSY)
    }

    #[cfg(unix)]
    #[test]
    fn a_busy_start_is_tried_again_until_it_works() {
        let mut calls = 0;
        let out = retry_busy(|| {
            calls += 1;
            if calls < 4 { Err(busy()) } else { Ok(calls) }
        });
        assert_eq!(out.unwrap(), 4);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_stays_busy_fails_after_a_bounded_time() {
        let mut calls = 0;
        let started = std::time::Instant::now();
        let err = retry_busy(|| -> io::Result<()> {
            calls += 1;
            Err(busy())
        })
        .unwrap_err();
        assert!(is_busy(&err), "{err}");
        assert_eq!(calls, ATTEMPTS);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn any_other_error_is_returned_at_once() {
        let mut calls = 0;
        let err = retry_busy(|| -> io::Result<()> {
            calls += 1;
            Err(io::Error::from(io::ErrorKind::NotFound))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(calls, 1);
    }

    /// The real case on Linux: the file is still open for writing when it
    /// is started, and closed a moment later.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_script_still_open_for_writing_starts_once_it_is_closed() {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("aegis-spawn-busy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("busy.sh");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o755)
            .open(&path)
            .unwrap();
        file.write_all(b"#!/bin/sh\necho started\n").unwrap();
        let err = Command::new(&path).output().unwrap_err();
        assert!(is_busy(&err), "the open file should be busy: {err}");
        let closer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(file);
        });
        let out = Command::new(&path).output_retrying().unwrap();
        closer.join().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "started\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

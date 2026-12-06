//! Writing a script a test then runs (#742), included by path from the
//! crates' tests.
//!
//! A test binary runs its tests on many threads. If the test process opens
//! a file for writing and another thread forks while that descriptor is
//! open, the child holds the write end until it execs; running the file in
//! that window fails with `ETXTBSY` ("Text file busy") on Linux. So the
//! script is written by a `sh` child instead: no write descriptor of it is
//! ever open in the test process, and the final `mv` swaps in a new inode,
//! so a script written again is never the one a command is running.

#![allow(dead_code)] // each test binary uses a different part

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Writes `text` to `path` as an executable (`0755`) script.
pub fn write_executable(path: &Path, text: &str) {
    let mut child = Command::new("sh")
        .args([
            "-c",
            r#"cat > "$1.tmp" && chmod 755 "$1.tmp" && mv -f "$1.tmp" "$1""#,
            "sh",
        ])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(text.as_bytes())
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
    let status = child.wait().expect("sh ran");
    assert!(
        status.success(),
        "cannot write {}: {status}",
        path.display()
    );
}

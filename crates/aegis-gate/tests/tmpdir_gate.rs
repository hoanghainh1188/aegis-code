//! #743: a command's `TMPDIR` stays short whatever the work dir, so a tool
//! that opens a Unix socket there (OpenTofu's providers, any go-plugin)
//! stays under the platform's limit (104 bytes on macOS, 108 on Linux).
//! It lasts for the whole gate run and is removed after it.

use crate::common;

use std::time::Duration;

use aegis_gate::{CancelToken, StepName, StepStatus};
use aegis_lang::Language;
use common::{Repo, profile};

/// Longest `TMPDIR` a gate command may get: room for a socket name after it.
const MAX: usize = 40;

#[test]
fn a_command_gets_a_short_tmpdir_that_is_removed_after_the_gate() {
    let repo = Repo::new("rust", &[]);
    let mark = repo.dir().parent().unwrap().join("tmpdirs");
    let test = format!(
        "echo \"$TMPDIR\" >> \"$MARK\"; \
         [ -d \"$TMPDIR\" ] && [ ${{#TMPDIR}} -le {MAX} ] || {{ echo \"long: $TMPDIR\"; exit 1; }}; \
         echo 'Running unittests src/lib.rs (target/debug/deps/fx-1)'; \
         echo 'test t ... ok'; echo 'test result: ok. 1 passed; 0 failed'"
    );
    let gate = profile(
        Language::Rust,
        &format!(
            r#"
[gate]
format = ["true"]
lint = ["true"]
coverage = false
test_output = "libtest"
test = ["sh", "-c", '''{test}''']
"#
        ),
    );
    let env = vec![("MARK".to_owned(), mark.display().to_string())];
    let report = repo.gate_with(
        &gate,
        None,
        Duration::from_secs(600),
        CancelToken::new(),
        env,
    );
    let step = report.step(StepName::Test).unwrap();
    assert_eq!(step.status, StepStatus::Passed, "{report}");
    let seen = std::fs::read_to_string(&mark).unwrap();
    let dirs: Vec<&str> = seen.lines().collect();
    assert!(!dirs.is_empty(), "the test command did not run");
    for dir in dirs {
        assert!(dir.len() <= MAX, "{dir}");
        assert!(
            !std::path::Path::new(dir).exists(),
            "{dir} is left after the gate"
        );
    }
}

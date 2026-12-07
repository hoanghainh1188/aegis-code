//! A dbt project's tests compared before the test step runs them (#761,
//! ADR 0022 prerequisite 2): a patch may not remove or change a data test,
//! a singular test or a unit test without declaring it.

use super::*;
use crate::dbt_manifest::{self, Change, MANIFEST};

impl<'a> Run<'a> {
    /// The test step's report when the patch removes or changes a test of
    /// the base that `allowed_test_changes` does not name; `None` to run
    /// the tests. Only for a repo whose tests the gate reads as dbt's.
    /// When the manifest cannot be written on either side, the build says
    /// why: the patch's fails the tests, the base's means no test runs
    /// there (#765).
    pub(super) fn undeclared_test_changes(&mut self) -> Result<Option<StepReport>, GateError> {
        let name = StepName::Test;
        let gate = &self.part.profile.gate;
        if gate.test_output != Some(TestOutput::Dbt) {
            return Ok(None);
        }
        let Some(command) = gate.test_manifest.clone() else {
            return Ok(None);
        };
        let argv = command.render(&[])?;
        let patched = self.run_in(&argv, false, "test-manifest")?;
        match patched.exit {
            Exit::Cancelled => return Ok(Some(StepReport::skipped(name, Skip::Cancelled))),
            e if !e.success() => return Ok(None),
            _ => {}
        }
        let base_dir = self.base_dir()?;
        let base = self.run_in(&argv, true, "test-manifest-base")?;
        match base.exit {
            Exit::Cancelled => return Ok(Some(StepReport::skipped(name, Skip::Cancelled))),
            e if !e.success() => return Ok(None),
            _ => {}
        }
        let ran = [&patched, &base];
        let read = |dir: &Path| -> Result<dbt_manifest::Tests, String> {
            let path = dir.join(MANIFEST);
            let json = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            dbt_manifest::read(&json)
        };
        let tests = read(&self.part.repo).and_then(|p| read(&base_dir).map(|b| (b, p)));
        let (on_base, with_patch) = match tests {
            Ok(both) => both,
            Err(e) => {
                let why = format!(
                    "`{}` wrote no dbt manifest the gate can read at `{MANIFEST}` ({e}); the \
                     gate compares the project's tests with it",
                    argv.join(" ")
                );
                return Ok(Some(report(name, StepStatus::Failed, &ran, why)));
            }
        };
        let allowed = &self.part.allowed_tests;
        let undeclared: Vec<Change> = dbt_manifest::changes(&on_base, &with_patch)
            .into_iter()
            .filter(|c| !allowed.iter().any(|a| c.declared_by(a)))
            .collect();
        if undeclared.is_empty() {
            return Ok(None);
        }
        let lines: Vec<String> = undeclared
            .iter()
            .map(|c| {
                let how = if c.removed { "removed" } else { "changed" };
                format!("- `{}` ({how}; dbt's name `{}`)", c.key, c.name)
            })
            .collect();
        let why = format!(
            "the patch removes or changes {} test(s) of the base without declaring them:\n{}\n\n\
             A data test is a test: fix the model, or leave a failure in the source data to \
             its owner, rather than weaken the test. If the test's expected result really had \
             to change, list it in `allowed_test_changes` by the name in backticks, with the \
             reason.",
            undeclared.len(),
            lines.join("\n")
        );
        Ok(Some(report(name, StepStatus::Failed, &ran, why)))
    }
}

//! The reproduction test step: it passes with the patch and fails on the
//! base revision. For a feature (#676), the acceptance tests the patch
//! writes pass with it, with no base run; for an upgrade (#755), the
//! regression tests it adds, if any, likewise.

use super::*;

impl<'a> Run<'a> {
    /// The reproduction test passes with the patch and fails on the base
    /// revision with only its own files copied in.
    pub(super) fn repro(&mut self) -> Result<StepReport, GateError> {
        let name = StepName::ReproTest;
        let command = match &self.part.profile.gate.repro_test {
            Step::Skipped(reason) => return Ok(StepReport::skipped(name, skip_of(*reason))),
            Step::Run(c) => c.clone(),
        };
        let acceptance = self.req.test_mode == TestMode::Acceptance;
        let upgrade = self.req.test_mode == TestMode::Upgrade;
        let Some(repro) = self.part.repro.clone() else {
            if upgrade {
                return Ok(StepReport::skipped(name, Skip::ByUpgrade));
            }
            if acceptance {
                let why = "a feature's patch must come with acceptance tests for its plan's \
                           criteria; none were given";
                return Ok(report(name, StepStatus::Failed, &[], why.into()));
            }
            return Ok(StepReport::skipped(name, Skip::NoReproTest));
        };
        if acceptance && let Some(why) = self.not_acceptance_tests(&repro) {
            return Ok(report(name, StepStatus::Failed, &[], why));
        }
        let format = self.part.profile.gate.test_output;
        // A policy check runs on the whole repo: there is no test file to
        // carry onto the base, and a file the patch fixed would carry the
        // fix there too (#746).
        let policy = is_policy_check(format);
        let repro = if policy {
            Repro {
                files: Vec::new(),
                ..repro
            }
        } else {
            repro
        };
        let argv = command.render(&[(Placeholder::Test, &repro.test)])?;
        let patched = self.run_in(&argv, false, "repro_test")?;
        match patched.exit {
            Exit::Cancelled => return Ok(StepReport::skipped(name, Skip::Cancelled)),
            e if !self.check_passed(policy, e, &patched, &repro) => {
                let detail = format!(
                    "`{}` does not pass with the patch ({}):\n{}",
                    repro.test,
                    exit_text(e),
                    tail(&patched.log)
                );
                return Ok(report(name, StepStatus::Failed, &[&patched], detail));
            }
            _ => {}
        }
        // A runner that exits 0 when the id selects nothing would pass on
        // the base too and be refused there for the wrong reason (#235).
        let patched_log = read_log(&patched.log);
        let ran_none = self.part.profile.gate.repro_ran_nothing(&patched_log)
            || format.is_some_and(|f| policy && ran_nothing(f, &patched_log));
        if ran_none {
            let detail = format!(
                "`{}` ran no test with the patch: no test has that id. Give the id in the form \
                 this language's test command takes, as its conventions say.",
                repro.test
            );
            return Ok(report(name, StepStatus::Failed, &[&patched], detail));
        }
        // A feature adds behavior: there is no base on which it must fail.
        // Nor for an upgrade, whose base fails as the pre-pass left it: its
        // tests are regression tests. With no base run to catch an id that
        // selects nothing, the tests the runner reports must include it.
        if acceptance || upgrade {
            let ran = self
                .part
                .profile
                .gate
                .test_output
                .and_then(|format| ran_tests(format, &read_log(&patched.log)));
            if ran.is_some_and(|ids| !ids.iter().any(|id| is_in(id, &repro.test))) {
                let detail = format!(
                    "`{}` ran no test with the patch: no test has that id. Give the id in the \
                     form this language's test command takes, as its conventions say.",
                    repro.test
                );
                return Ok(report(name, StepStatus::Failed, &[&patched], detail));
            }
            return Ok(report(name, StepStatus::Passed, &[&patched], String::new()));
        }
        let repo = self
            .part
            .repo
            .canonicalize()
            .map_err(|e| GateError::io(&self.part.repo, &e))?;
        let sources = repro
            .files
            .iter()
            .map(|f| regular_file_in(&repo, f))
            .collect::<Result<Vec<_>, _>>()?;
        let base_dir = self.base_dir()?;
        // Files the base has and the patch changes: the copy brings every
        // change of the patch in them, a fix there too (#140).
        let carried: Vec<&str> = repro
            .files
            .iter()
            .filter(|f| base_dir.join(f).exists())
            .filter(|f| self.part.changes.iter().any(|c| &c.path == *f))
            .map(String::as_str)
            .collect();
        for (file, from) in repro.files.iter().zip(&sources) {
            let to = base_dir.join(file);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| GateError::io(parent, &e))?;
            }
            std::fs::copy(from, &to).map_err(|e| GateError::io(from, &e))?;
        }
        let base = self.run_in(&argv, true, "repro_test-base");
        if let Some(tree) = &self.base_tree {
            let files: Vec<String> = repro.files.iter().map(|f| self.part.shown(f)).collect();
            tree.restore(self.req.repo, &self.base, &files)?;
        }
        let base = base?;
        let ran = [&patched, &base];
        let harness = self.part.profile.gate.harness.as_ref();
        let failed_on_base = match (base.exit, self.part.profile.gate.test_output) {
            (Exit::Cancelled, _) => return Ok(StepReport::skipped(name, Skip::Cancelled)),
            (Exit::TimedOut, _) => {
                let why = format!("`{}` timed out on the base revision", repro.test);
                return Ok(report(name, StepStatus::Failed, &ran, why));
            }
            // A policy check fails on the base when it reports the named
            // check failing, whatever the exit code.
            (_, Some(format)) if policy => {
                let log = read_log(&base.log);
                failing_on_base(format, harness, &log)
                    .iter()
                    .any(|id| names_test(format, id, &repro.test))
            }
            (e, _) if e.success() => false,
            // The test itself must fail there, not the build around it.
            (_, Some(format)) => {
                let log = read_log(&base.log);
                failing_on_base(format, harness, &log)
                    .iter()
                    .any(|id| names_test(format, id, &repro.test))
                    || selection_failed(format, &log)
            }
            (e, None) => matches!(e, Exit::Code(_)),
        };
        if failed_on_base {
            return Ok(report(name, StepStatus::Passed, &ran, String::new()));
        }
        if let Some(step) = self.base_stops_on_its_own(&argv, &repro, &patched, &base)? {
            return Ok(step);
        }
        let reported = |r: &Ran| {
            let format = self.part.profile.gate.test_output?;
            let ids = ran_tests(format, &read_log(&r.log))?;
            Some(ids.iter().any(|id| is_in(id, &repro.test)))
        };
        let why = if base.exit.success()
            && reported(&patched) == Some(true)
            && reported(&base) == Some(false)
        {
            format!(
                "`{}` did not run on the base revision: no test by that name is there. Only the \
                 files in `repro_test.files` ({}) are copied onto the base; a test written inside \
                 a source file the fix changes is not there. Put the reproduction test in a file \
                 that holds only tests and list that file.",
                repro.test,
                quoted(&repro.files)
            )
        } else if base.exit.success() {
            let mut why = format!(
                "`{}` also passes on the base revision, without the fix: it does not reproduce \
                 the issue",
                repro.test
            );
            if !carried.is_empty() {
                why.push_str(&format!(
                    ". The patch also changes {}, copied onto the base with the test: if the fix \
                     is in there, it was copied too. Put the reproduction test in a file that \
                     holds only tests.",
                    quoted(&carried)
                ));
            }
            why
        } else {
            format!(
                "`{}` did not run as a failing test on the base revision ({}):\n{}",
                repro.test,
                exit_text(base.exit),
                tail(&base.log)
            )
        };
        Ok(report(name, StepStatus::Failed, &ran, why))
    }

    /// Whether the patched run of the reproduction passed: its exit code,
    /// or for a policy check, a report in which the named check does not
    /// fail (#746). No report means the run stopped before the check (a
    /// refused `checkov:skip`).
    fn check_passed(&self, policy: bool, exit: Exit, patched: &Ran, repro: &Repro) -> bool {
        let Some(format) = self.part.profile.gate.test_output.filter(|_| policy) else {
            return exit.success();
        };
        if exit == Exit::TimedOut {
            return false;
        }
        let log = read_log(&patched.log);
        reported(format, &log)
            && !failing_tests_with(format, None, &log)
                .iter()
                .any(|id| names_test(format, id, &repro.test))
    }

    /// The step's report when no test runs on the base revision at all,
    /// with the repro's files copied in and, when there are any, without
    /// them (#765): a project that does not compile. That failure stands
    /// for the reproduction, and the test step then requires the whole
    /// test command to pass with the patch. A base that stops only once
    /// the files are copied in is refused as before: the test broke the
    /// build around it.
    fn base_stops_on_its_own(
        &self,
        argv: &[String],
        repro: &Repro,
        patched: &Ran,
        base: &Ran,
    ) -> Result<Option<StepReport>, GateError> {
        let name = StepName::ReproTest;
        let Some(format) = self.part.profile.gate.test_output else {
            return Ok(None);
        };
        let stopped =
            |r: &Ran| !r.exit.success() && stopped_before_tests(format, &read_log(&r.log));
        if !stopped(base) {
            return Ok(None);
        }
        let alone = if repro.files.is_empty() {
            None
        } else {
            let ran = self.run_in(argv, true, "repro_test-base-alone")?;
            if ran.exit == Exit::Cancelled {
                return Ok(Some(StepReport::skipped(name, Skip::Cancelled)));
            }
            Some(ran)
        };
        if !stopped(alone.as_ref().unwrap_or(base)) {
            return Ok(None);
        }
        let mut ran = vec![patched, base];
        ran.extend(alone.as_ref());
        let detail = format!(
            "no test runs on the base revision ({}): it stops before its tests, e.g. a project \
             that does not compile. That failure stands for the reproduction; the test step \
             requires the whole test command to pass with the patch.",
            exit_text(base.exit)
        );
        Ok(Some(report(name, StepStatus::Passed, &ran, detail)))
    }

    /// Why `repro` cannot be a feature's acceptance tests, if it cannot:
    /// each of its files is one the patch adds or changes (tests written
    /// for the plan, not old ones pointed at), and the patch changes more
    /// than them (the feature itself).
    fn not_acceptance_tests(&self, repro: &Repro) -> Option<String> {
        if repro.files.is_empty() {
            return Some(format!(
                "`{}`: the acceptance tests name no file; list the files that hold them",
                repro.test
            ));
        }
        let changed = |f: &String| {
            self.part.changes.iter().any(|c| &c.path == f) && self.part.repo.join(f).is_file()
        };
        let old: Vec<&String> = repro.files.iter().filter(|f| !changed(f)).collect();
        if !old.is_empty() {
            return Some(format!(
                "the acceptance tests must be written by the patch, but it does not add or \
                 change {}",
                quoted(&old)
            ));
        }
        let beyond = self
            .part
            .changes
            .iter()
            .any(|c| !repro.files.contains(&c.path));
        (!beyond).then(|| {
            format!(
                "the patch changes only its acceptance tests ({}): it implements nothing for \
                 them to accept",
                quoted(&repro.files)
            )
        })
    }
}

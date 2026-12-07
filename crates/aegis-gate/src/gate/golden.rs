//! The Golden Master of a dbt project's marts (#763, ADR 0022
//! prerequisite 4), after its tests pass: each mart as the base revision
//! builds it, compared with the patch's.

use serde_json::Value;

use super::*;
use crate::dbt_manifest::MANIFEST;
use crate::golden_master::{
    self, Difference, MAX_MARTS, Mart, build_command, compare, declared, has_model, rows,
    show_command,
};

/// What the comparison found, mart by mart.
#[derive(Default)]
struct Found {
    changed: Vec<(Mart, String)>,
    same: usize,
    declared: Vec<String>,
    not_recorded: Vec<String>,
}

impl<'a> Run<'a> {
    /// `passed`, the test step's report, failed when the patch changes a
    /// mart the base builds and does not declare it. Only for a dbt repo
    /// with `golden_master`, on a passed step.
    pub(super) fn golden_master(&mut self, passed: StepReport) -> Result<StepReport, GateError> {
        let gate = &self.part.profile.gate;
        if !gate.golden_master || passed.status != StepStatus::Passed {
            return Ok(passed);
        }
        // A sidecar database starts empty before each command, so a mart
        // built by one is gone for the next (ADR 0013).
        if self
            .req
            .sidecars
            .as_ref()
            .is_some_and(|s| !s.specs.is_empty())
        {
            return Ok(noted(
                passed,
                "Golden Master not recorded: the repo's database is a sidecar, emptied before \
                 each command",
                &[],
            ));
        }
        let test = gate.test.render(&[])?;
        let Some(build) = build_command(&test) else {
            return Ok(noted(
                passed,
                "Golden Master not recorded: the test command is neither `dbt build` nor \
                 `dbt test`",
                &[],
            ));
        };
        self.base_tree()?;
        let base_build = self.run_in(&build, true, "golden-build-base")?;
        if base_build.exit == Exit::Cancelled {
            return Ok(StepReport::skipped(StepName::Test, Skip::Cancelled));
        }
        let base_dir = self.base_dir()?;
        let Some(on_base) = manifest(&base_dir) else {
            return Ok(noted(
                passed,
                &format!("Golden Master not recorded: the base's build wrote no `{MANIFEST}`"),
                &[&base_build],
            ));
        };
        let marts = golden_master::marts(&on_base);
        if marts.is_empty() {
            return Ok(passed);
        }
        let patched_build = self.run_in(&build, false, "golden-build")?;
        if patched_build.exit == Exit::Cancelled {
            return Ok(StepReport::skipped(StepName::Test, Skip::Cancelled));
        }
        let with_patch = manifest(&self.part.repo);
        let mut ran = vec![base_build, patched_build];
        let mut found = Found::default();
        for mart in marts.iter().take(MAX_MARTS) {
            if self.compare_mart(mart, &test, with_patch.as_ref(), &mut ran, &mut found)? {
                return Ok(StepReport::skipped(StepName::Test, Skip::Cancelled));
            }
        }
        if marts.len() > MAX_MARTS {
            found.not_recorded.push(format!(
                "{} more marts (at most {MAX_MARTS} are recorded)",
                marts.len() - MAX_MARTS
            ));
        }
        Ok(self.golden_report(passed, &found, &ran))
    }

    /// Records `mart` on the base and compares the patch's with it, into
    /// `found`; whether it was cancelled.
    fn compare_mart(
        &self,
        mart: &Mart,
        test: &[String],
        with_patch: Option<&Value>,
        ran: &mut Vec<Ran>,
        found: &mut Found,
    ) -> Result<bool, GateError> {
        let declared = declared(&mart.name, &self.part.allowed_tests);
        if declared.whole {
            found
                .declared
                .push(format!("{}:{}", mart.name, golden_master::KIND));
            return Ok(false);
        }
        let show = show_command(test, &mart.name).expect("the build command came from it");
        let base = self.run_in(&show, true, &format!("golden-base-{}", mart.name))?;
        let cancelled = base.exit == Exit::Cancelled;
        let base_rows = base
            .exit
            .success()
            .then(|| rows(&read_log(&base.log)))
            .flatten();
        ran.push(base);
        if cancelled {
            return Ok(true);
        }
        let Some(base_rows) = base_rows else {
            found
                .not_recorded
                .push(format!("`{}` (it does not build on the base)", mart.name));
            return Ok(false);
        };
        if with_patch.is_some_and(|m| !has_model(m, &mart.name)) {
            found
                .changed
                .push((mart.clone(), "the patch removes the mart".into()));
            return Ok(false);
        }
        let patched = self.run_in(&show, false, &format!("golden-{}", mart.name))?;
        let cancelled = patched.exit == Exit::Cancelled;
        let patched_rows = patched
            .exit
            .success()
            .then(|| rows(&read_log(&patched.log)))
            .flatten();
        ran.push(patched);
        if cancelled {
            return Ok(true);
        }
        let Some(patched_rows) = patched_rows else {
            found
                .changed
                .push((mart.clone(), "it does not build with the patch".into()));
            return Ok(false);
        };
        found.declared.extend(
            declared
                .columns
                .iter()
                .map(|c| format!("{}.{c}:{}", mart.name, golden_master::KIND)),
        );
        match compare(mart, &base_rows, &patched_rows, &declared.columns) {
            None => found.same += 1,
            Some(diff) => found.changed.push((mart.clone(), described(&diff))),
        }
        Ok(false)
    }

    fn golden_report(&self, passed: StepReport, found: &Found, ran: &[Ran]) -> StepReport {
        let ran: Vec<&Ran> = ran.iter().collect();
        let mut notes = Vec::new();
        if !found.declared.is_empty() {
            notes.push(format!("declared changes: {}", quoted(&found.declared)));
        }
        if !found.not_recorded.is_empty() {
            notes.push(format!("not recorded: {}", found.not_recorded.join(", ")));
        }
        if found.changed.is_empty() {
            let mut line = format!(
                "Golden Master: {} mart(s) as on the base revision",
                found.same
            );
            for note in &notes {
                line.push_str(&format!("; {note}"));
            }
            return noted(passed, &line, &ran);
        }
        let marts: Vec<String> = found
            .changed
            .iter()
            .map(|(mart, how)| format!("- `{}`: {how}", mart.name))
            .collect();
        let example = &found.changed[0].0.name;
        let mut why = format!(
            "the patch changes {} mart(s) the base revision builds (Golden Master, ADR \
             0022):\n{}\n\nThe gate records each mart on the base revision and compares the \
             patch's with it. A mart with a `unique` test is compared on that key: the rows \
             whose key is unique on the base must stay as they were. Data tests check \
             constraints, not values, so this is what sees a fix that moves other numbers. If \
             the fix had to change them, declare the mart (`{example}:golden`) or a column \
             (`{example}.<column>:golden`) in `allowed_test_changes`, with the reason.",
            found.changed.len(),
            marts.join("\n"),
        );
        for note in &notes {
            why.push_str(&format!("\n{note}"));
        }
        let failed = report(StepName::Test, StepStatus::Failed, &ran, why);
        StepReport {
            duration: passed.duration + failed.duration,
            logs: passed.logs.into_iter().chain(failed.logs).collect(),
            ..failed
        }
    }
}

/// The manifest the last dbt command wrote in `dir`.
fn manifest(dir: &Path) -> Option<Value> {
    let json = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
    serde_json::from_str(&json).ok()
}

fn described(diff: &Difference) -> String {
    let how = match &diff.key {
        Some(key) => format!(
            "{} of the {} rows whose `{key}` is unique on the base differ",
            diff.count, diff.compared
        ),
        None => format!(
            "{} rows differ from the base's {} (no `unique` test: compared as a whole)",
            diff.count, diff.compared
        ),
    };
    let mut lines = vec![how];
    lines.extend(diff.shown.iter().map(|l| format!("    {l}")));
    if diff.count > diff.shown.len() {
        lines.push(format!("    … and {} more", diff.count - diff.shown.len()));
    }
    lines.join("\n")
}

/// `step` with `note` added to its detail, and `ran`'s logs and time.
fn noted(step: StepReport, note: &str, ran: &[&Ran]) -> StepReport {
    let detail = match step.detail.is_empty() {
        true => note.to_owned(),
        false => format!("{}\n\n{note}", step.detail),
    };
    StepReport {
        duration: step.duration + ran.iter().map(|r| r.duration).sum::<Duration>(),
        logs: step
            .logs
            .into_iter()
            .chain(ran.iter().map(|r| r.log.clone()))
            .collect(),
        detail,
        ..step
    }
}

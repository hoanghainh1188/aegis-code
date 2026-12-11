//! The test step of an upgrade job (#755, ADR 0020 follow-up (d)). The
//! base fails as the platform's pre-pass left it, often before any test
//! runs, so there is nothing to compare failing tests with: the whole test
//! command must pass with the patch. What keeps that honest is that the
//! patch may change the base's tests only to follow the upgrade (imports,
//! renamed APIs): a test file it deletes, or one left with fewer tests or
//! assertions, or with more skip markers, is refused before any test runs.

use super::*;
use crate::scope::{SKIP_PATTERNS, is_test_file};

impl<'a> Run<'a> {
    /// The whole test command passes with the patch; a test that failed
    /// once runs again, and only one that fails every time counts (#104).
    pub(super) fn upgrade_test(&mut self) -> Result<StepReport, GateError> {
        let name = StepName::Test;
        if let Some(why) = self.weakened_tests()? {
            return Ok(report(name, StepStatus::Failed, &[], why));
        }
        let argv = self.part.profile.gate.test.render(&[])?;
        let patched = self.run_in(&argv, false, "test")?;
        let fail = |ran: &[&Ran], why: String| Ok(report(name, StepStatus::Failed, ran, why));
        match patched.exit {
            Exit::Cancelled => return Ok(StepReport::skipped(name, Skip::Cancelled)),
            e if e.success() => {
                return Ok(report(name, StepStatus::Passed, &[&patched], String::new()));
            }
            Exit::Code(_) => {}
            e => {
                let why = format!("the tests: {}:\n{}", exit_text(e), tail(&patched.log));
                return fail(&[&patched], why);
            }
        }
        let harness = self.part.profile.gate.harness.as_ref();
        let format = self.part.profile.gate.test_output;
        let failing = format
            .map(|f| failing_tests_with(f, harness, &read_log(&patched.log)))
            .unwrap_or_default();
        let (Some(format), false) = (format, failing.is_empty()) else {
            return fail(
                &[&patched],
                format!(
                    "the test command fails with the upgrade ({}), e.g. the project does not \
                     compile yet. An upgrade has no base run to compare with: the whole test \
                     command must pass.\n{}",
                    exit_text(patched.exit),
                    tail(&patched.log)
                ),
            );
        };
        let Some((again, broken)) = self.rerun(&failing, format, &argv)? else {
            return Ok(StepReport::skipped(name, Skip::Cancelled));
        };
        let mut ran: Vec<&Ran> = vec![&patched];
        ran.extend(again.iter());
        if broken.is_empty() {
            let detail = format!(
                "{} tests failed once and passed when run again (flaky):\n{}",
                failing.len(),
                list(&failing)
            );
            return Ok(report(name, StepStatus::Passed, &ran, detail));
        }
        let last = again.last().expect("at least one rerun");
        fail(
            &ran,
            format!(
                "{} tests fail with the upgrade. An upgrade has no base run to compare with: the \
                 whole test command must pass, tests that already failed before it included.\n\
                 {}\n\n{}",
                broken.len(),
                list(&broken),
                tail(&last.log)
            ),
        )
    }

    /// Why the patch weakens the base's tests, if it does: test files it
    /// deletes (one moved under the same name counts as kept), and ones
    /// with fewer tests or assertions, or more skip markers, than before.
    fn weakened_tests(&self) -> Result<Option<String>, GateError> {
        let mut before_after = Vec::new();
        let mut added = Vec::new();
        for change in &self.part.changes {
            if change.gitlink || !is_test_file(&change.path) {
                continue;
            }
            let shown = self.part.shown(&change.path);
            let before = git::show(self.req.repo, &self.base, &shown)?;
            let path = self.part.repo.join(&change.path);
            let after = match std::fs::read_to_string(&path) {
                Ok(text) => Some(text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                // Not text: nothing to count either side.
                Err(e) if e.kind() == std::io::ErrorKind::InvalidData => continue,
                Err(e) => return Err(GateError::io(&path, &e)),
            };
            match (before, after) {
                (Some(before), after) => before_after.push((shown, before, after)),
                (None, Some(after)) => added.push((file_name(&change.path).to_owned(), after)),
                (None, None) => {}
            }
        }
        let mut problems = Vec::new();
        for (shown, before, after) in &before_after {
            let was = TestCounts::of(before);
            let (now, moved) = match after {
                Some(after) => (TestCounts::of(after), false),
                None => {
                    let name = file_name(shown);
                    match added.iter().find(|(n, _)| n == name) {
                        Some((_, text)) => (TestCounts::of(text), true),
                        None => {
                            problems.push(format!("- `{shown}`: deleted"));
                            continue;
                        }
                    }
                }
            };
            let what = was.weakened_by(&now);
            if !what.is_empty() {
                let moved = if moved { " (moved)" } else { "" };
                problems.push(format!("- `{shown}`{moved}: {}", what.join(", ")));
            }
        }
        if problems.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!(
            "the patch weakens tests the base has:\n{}\n\nIn an upgrade the whole test command \
             must pass, so the base's tests are what hold the behavior: change them only to \
             follow the upgrade (imports, renamed APIs), keeping every test and assertion. Where \
             the upgrade replaced an assertion API, write the same checks with the new one.",
            problems.join("\n")
        )))
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// What a test file holds, counted line by line outside comments and
/// imports: a heuristic across languages, not a parser.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct TestCounts {
    tests: usize,
    assertions: usize,
    skips: usize,
}

/// Markers that declare a test, matched as whole tokens.
const TEST_MARKERS: &[&str] = &[
    "@Test",
    "@ParameterizedTest",
    "@RepeatedTest",
    "@TestFactory",
    "@TestTemplate",
    "#[test]",
    "#[tokio::test",
    "#[rstest",
    "[Fact",
    "[Theory",
    "[Test]",
    "[TestMethod",
    "[TestCase",
    "func Test",
    "def test_",
    "it(",
    "test(",
];

/// Go's `testing.T` calls that fail a test, after a `.`.
const GO_FAILURES: &[&str] = &["Error", "Errorf", "Fatal", "Fatalf", "Fail", "FailNow"];

impl TestCounts {
    fn of(text: &str) -> Self {
        let mut counts = Self::default();
        for line in text.lines().map(str::trim) {
            if is_comment(line) || is_import(line) {
                continue;
            }
            counts.tests += TEST_MARKERS.iter().map(|m| tokens(line, m)).sum::<usize>();
            counts.assertions += assertions(line);
            counts.skips += SKIP_PATTERNS
                .iter()
                .map(|p| line.matches(p).count())
                .sum::<usize>();
        }
        counts
    }

    /// What `now` lost of `self`, in words.
    fn weakened_by(&self, now: &Self) -> Vec<String> {
        let mut what = Vec::new();
        if now.tests < self.tests {
            what.push(format!("{} tests, {} before", now.tests, self.tests));
        }
        if now.assertions < self.assertions {
            what.push(format!(
                "{} assertions, {} before",
                now.assertions, self.assertions
            ));
        }
        if now.skips > self.skips {
            what.push(format!("{} skip markers, {} before", now.skips, self.skips));
        }
        what
    }
}

fn is_comment(line: &str) -> bool {
    line.starts_with("//")
        || line.starts_with("/*")
        || line.starts_with('*')
        || line.starts_with("--")
        || (line.starts_with('#') && !line.starts_with("#["))
}

fn is_import(line: &str) -> bool {
    [
        "import ",
        "use ",
        "from ",
        "using ",
        "package ",
        "extern crate ",
    ]
    .iter()
    .any(|p| line.starts_with(p))
}

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Occurrences of `marker` in `line` as a token: not inside an identifier
/// on its left (nor after a `.`), nor, for an annotation, on its right
/// (`@TestConfiguration` is no `@Test`). Other markers are prefixes:
/// `def test_` starts `def test_total`.
fn tokens(line: &str, marker: &str) -> usize {
    let whole = marker.starts_with('@');
    line.match_indices(marker)
        .filter(|(i, _)| {
            let before = line[..*i].chars().last();
            let after = line[i + marker.len()..].chars().next();
            !before.is_some_and(|c| ident(c) || c == '.') && !(whole && after.is_some_and(ident))
        })
        .count()
}

/// Identifiers that make a check: any holding `assert` or `expect`, one
/// starting with `verify` or `should`, and after a `.`, pytest's `raises`
/// and Go's failing calls.
fn assertions(line: &str) -> usize {
    let mut count = 0;
    let mut start = None;
    for (i, c) in line
        .char_indices()
        .chain(std::iter::once((line.len(), ' ')))
    {
        match (start, ident(c)) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                let word = &line[s..i];
                let lower = word.to_lowercase();
                let after_dot = line[..s].ends_with('.');
                if lower.contains("assert")
                    || lower.contains("expect")
                    || lower.starts_with("verify")
                    || lower.starts_with("should")
                    || (after_dot && (word == "raises" || GO_FAILURES.contains(&word)))
                {
                    count += 1;
                }
                start = None;
            }
            _ => {}
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_java_test_file_is_counted_outside_imports_and_comments() {
        let text = "import static org.junit.Assert.assertEquals;\n\
                    // assertTrue(x) was here\n\
                    class FooTests {\n\
                      @Test\n  void a() { assertEquals(1, f()); assertThat(g()).isTrue(); }\n\
                      @Test @Disabled\n  void b() { mvc.perform(get(\"/\")).andExpect(status().isOk()); }\n\
                      @TestConfiguration static class C {}\n\
                    }\n";
        assert_eq!(
            TestCounts::of(text),
            TestCounts {
                tests: 2,
                assertions: 3,
                skips: 1
            }
        );
    }

    #[test]
    fn rust_python_go_and_js_tests_are_counted() {
        let rust = "#[test]\nfn a() { assert_eq!(f(), 1); }\n#[tokio::test]\nasync fn b() {}\n";
        assert_eq!(TestCounts::of(rust).tests, 2);
        assert_eq!(TestCounts::of(rust).assertions, 1);
        let py = "def test_a():\n    assert f() == 1\n    with pytest.raises(E):\n        g()\n\
                  # def test_old(): pass\n";
        assert_eq!(TestCounts::of(py).tests, 1);
        assert_eq!(TestCounts::of(py).assertions, 2);
        let go = "func TestA(t *testing.T) {\n\tif f() != 1 { t.Errorf(\"no\") }\n}\n";
        assert_eq!(TestCounts::of(go).tests, 1);
        assert_eq!(TestCounts::of(go).assertions, 1);
        let js = "it('works', () => { expect(f()).toBe(1); });\nmytest(1);\nlist.test(2);\n";
        assert_eq!(TestCounts::of(js).tests, 1);
        assert_eq!(TestCounts::of(js).assertions, 1);
    }

    #[test]
    fn following_an_api_rename_keeps_the_counts() {
        let before = "import javax.validation.Validator;\n@Test\nvoid a() { assertThat(v.validate(p)).hasSize(1); }\n";
        let after = "import jakarta.validation.Validator;\n@Test\nvoid a() { assertThat(v.validate(p)).hasSize(1); }\n";
        let was = TestCounts::of(before);
        assert!(was.weakened_by(&TestCounts::of(after)).is_empty());
    }

    #[test]
    fn a_removed_test_or_assertion_or_an_added_skip_is_named() {
        let was = TestCounts {
            tests: 2,
            assertions: 3,
            skips: 0,
        };
        let now = TestCounts {
            tests: 1,
            assertions: 2,
            skips: 1,
        };
        assert_eq!(
            was.weakened_by(&now),
            [
                "1 tests, 2 before",
                "2 assertions, 3 before",
                "1 skip markers, 0 before"
            ]
        );
    }
}

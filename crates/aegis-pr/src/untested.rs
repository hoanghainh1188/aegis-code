//! The changed files of an upgrade PR that no test reaches (#756, ADR
//! 0020): from the per-line hits of the report the gate's coverage step
//! wrote and the lines the patch changes, the files where no test ran any
//! changed line. An upgrade rewrites code the tests may never load (a
//! security configuration the tests switch off); the reviewer is told so.

use std::collections::{BTreeMap, BTreeSet};

/// The lines of one file a coverage report says ran and did not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileLines {
    pub hit: BTreeSet<u32>,
    pub missed: BTreeSet<u32>,
}

impl FileLines {
    fn add(&mut self, line: u32, ran: bool) {
        if ran {
            self.missed.remove(&line);
            self.hit.insert(line);
        } else if !self.hit.contains(&line) {
            self.missed.insert(line);
        }
    }

    fn merge(&mut self, other: &FileLines) {
        for &l in &other.hit {
            self.add(l, true);
        }
        for &l in &other.missed {
            self.add(l, false);
        }
    }
}

/// A coverage report's lines by file, its paths as the report gives them.
pub type FileCoverage = BTreeMap<String, FileLines>;

/// Per-file lines of an LCOV report: `SF:` then `DA:<line>,<count>`.
pub fn lcov_files(text: &str) -> FileCoverage {
    let mut files = FileCoverage::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(path) = line.strip_prefix("SF:") {
            current = Some(path.to_owned());
            files.entry(path.to_owned()).or_default();
        } else if line == "end_of_record" {
            current = None;
        } else if let (Some(path), Some(da)) = (&current, line.strip_prefix("DA:")) {
            let mut f = da.split(',');
            let (Some(Ok(n)), Some(Ok(count))) = (
                f.next().map(str::parse::<u32>),
                f.next().map(|c| c.trim().parse::<f64>()),
            ) else {
                continue;
            };
            if let Some(lines) = files.get_mut(path) {
                lines.add(n, count > 0.0);
            }
        }
    }
    files
}

/// The tags of an XML text, each as `<name attr="…" …` without its `>`.
fn tags(text: &str) -> impl Iterator<Item = &str> {
    text.split('<').skip(1).filter_map(|t| t.split('>').next())
}

/// The value of `name="…"` (or `'…'`) in `tag`.
fn attribute<'t>(tag: &'t str, name: &str) -> Option<&'t str> {
    let key = format!("{name}=");
    let rest = tag.match_indices(&key).find_map(|(at, _)| {
        let after_space = tag[..at].ends_with([' ', '\t', '\n', '\r']);
        after_space.then(|| &tag[at + key.len()..])
    })?;
    let quote = rest.chars().next().filter(|q| *q == '"' || *q == '\'')?;
    rest[1..].split(quote).next()
}

fn tag_name(tag: &str) -> &str {
    tag.split([' ', '\t', '\n', '\r', '/']).next().unwrap_or("")
}

/// Per-file lines of a Cobertura report: each `<class filename=…>`'s
/// `<line number=… hits=…>`. The paths are relative to one of its
/// `<source>`s, which [`untested`] matches by suffix.
pub fn cobertura_files(text: &str) -> FileCoverage {
    let mut files = FileCoverage::new();
    let mut current: Option<String> = None;
    for tag in tags(text) {
        match tag_name(tag) {
            "class" => {
                current = attribute(tag, "filename").map(str::to_owned);
                if let Some(path) = &current {
                    files.entry(path.clone()).or_default();
                }
            }
            "line" => {
                let (Some(path), Some(n), Some(hits)) = (
                    &current,
                    attribute(tag, "number").and_then(|n| n.parse::<u32>().ok()),
                    attribute(tag, "hits").and_then(|h| h.parse::<u64>().ok()),
                ) else {
                    continue;
                };
                if let Some(lines) = files.get_mut(path) {
                    lines.add(n, hits > 0);
                }
            }
            _ => {}
        }
    }
    files
}

/// Per-file lines of a JaCoCo XML report: each `<sourcefile>` of a
/// `<package>`, at `<package>/<sourcefile>`, a line ran when it has
/// covered instructions (`ci`).
pub fn jacoco_files(text: &str) -> FileCoverage {
    let mut files = FileCoverage::new();
    let mut package = String::new();
    let mut current: Option<String> = None;
    for tag in tags(text) {
        match tag_name(tag) {
            "package" => {
                package = attribute(tag, "name").unwrap_or_default().to_owned();
                current = None;
            }
            "sourcefile" => {
                current = attribute(tag, "name").map(|name| match package.as_str() {
                    "" => name.to_owned(),
                    p => format!("{p}/{name}"),
                });
                if let Some(path) = &current {
                    files.entry(path.clone()).or_default();
                }
            }
            "line" => {
                let (Some(path), Some(n), Some(ci)) = (
                    &current,
                    attribute(tag, "nr").and_then(|n| n.parse::<u32>().ok()),
                    attribute(tag, "ci").and_then(|c| c.parse::<u64>().ok()),
                ) else {
                    continue;
                };
                if let Some(lines) = files.get_mut(path) {
                    lines.add(n, ci > 0);
                }
            }
            _ => {}
        }
    }
    files
}

/// Why no test reaches a changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The report does not name the file: no test loaded it.
    NotLoaded,
    /// The report names it, and none of its changed lines that run code
    /// ran: these lines.
    LinesNotRun(Vec<u32>),
}

/// A changed file no test reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Untested {
    /// Relative to the repo root.
    pub path: String,
    pub reach: Reach,
}

/// What the PR of an upgrade says of the changed files no test reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UntestedChanges {
    /// No coverage report the platform reads: it cannot tell.
    Unknown,
    /// The changed files no test reaches; none when every one is.
    Known(Vec<Untested>),
}

/// Whether report path `reported` names repo path `changed`: one ends
/// with the other, whole path components, as a report gives paths
/// absolute, relative to its part, or from a source root (`org/x/A.java`).
fn names(reported: &str, changed: &str) -> bool {
    let r: Vec<&str> = reported
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let c: Vec<&str> = changed.split('/').filter(|c| !c.is_empty()).collect();
    !r.is_empty() && !c.is_empty() && (r.ends_with(&c) || c.ends_with(&r))
}

/// The files of `changed` (repo path, its changed new-side lines) where no
/// test ran a changed line, by the merged `coverage` of the reports. A file
/// whose changed lines run no code (comments, imports) is not listed, nor
/// one with no line on the new side.
pub fn untested(changed: &BTreeMap<String, Vec<u32>>, coverage: &[FileCoverage]) -> Vec<Untested> {
    let mut out = Vec::new();
    for (path, lines) in changed {
        if lines.is_empty() {
            continue;
        }
        let mut file = FileLines::default();
        let mut named = false;
        for (reported, l) in coverage.iter().flatten() {
            if names(reported, path) {
                named = true;
                file.merge(l);
            }
        }
        if !named {
            out.push(Untested {
                path: path.clone(),
                reach: Reach::NotLoaded,
            });
            continue;
        }
        let runs_code: Vec<u32> = lines
            .iter()
            .copied()
            .filter(|l| file.hit.contains(l) || file.missed.contains(l))
            .collect();
        if !runs_code.is_empty() && !runs_code.iter().any(|l| file.hit.contains(l)) {
            out.push(Untested {
                path: path.clone(),
                reach: Reach::LinesNotRun(runs_code),
            });
        }
    }
    out
}

/// `3–5, 9` for lines 3, 4, 5 and 9.
pub fn line_ranges(lines: &[u32]) -> String {
    let mut sorted = lines.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for l in sorted {
        match ranges.last_mut() {
            Some((_, end)) if *end + 1 == l => *end = l,
            _ => ranges.push((l, l)),
        }
    }
    ranges
        .iter()
        .map(|(a, b)| {
            if a == b {
                a.to_string()
            } else {
                format!("{a}–{b}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(entries: &[(&str, &[u32])]) -> BTreeMap<String, Vec<u32>> {
        entries
            .iter()
            .map(|(p, l)| ((*p).to_owned(), l.to_vec()))
            .collect()
    }

    #[test]
    fn reads_the_lines_of_lcov_cobertura_and_jacoco() {
        let lcov = "TN:\nSF:/work/src/a.ts\nDA:1,3\nDA:2,0\nDA:3,0,abc\nend_of_record\n";
        let a = &lcov_files(lcov)["/work/src/a.ts"];
        assert_eq!(a.hit, BTreeSet::from([1]));
        assert_eq!(a.missed, BTreeSet::from([2, 3]));

        let xml = r#"<coverage><packages><package name="p"><classes>
            <class name="p.a" filename="p/a.py" line-rate="0.5"><methods/><lines>
            <line number="1" hits="1"/><line number="2" hits="0"/></lines></class>
            </classes></package></packages></coverage>"#;
        let a = &cobertura_files(xml)["p/a.py"];
        assert_eq!((a.hit.len(), a.missed.len()), (1, 1));

        let jacoco = r#"<?xml version="1.0"?><!DOCTYPE report><report name="r">
            <package name="org/x/security"><class name="org/x/security/Cfg"/>
            <sourcefile name="Cfg.java"><line nr="10" mi="4" ci="0" mb="0" cb="0"/>
            <line nr="11" mi="0" ci="2" mb="0" cb="0"/></sourcefile></package>
            <package name=""><sourcefile name="Top.java"><line nr="1" mi="0" ci="1"/></sourcefile></package>
            </report>"#;
        let files = jacoco_files(jacoco);
        let cfg = &files["org/x/security/Cfg.java"];
        assert_eq!(cfg.hit, BTreeSet::from([11]));
        assert_eq!(cfg.missed, BTreeSet::from([10]));
        assert!(files.contains_key("Top.java"));
    }

    #[test]
    fn a_line_that_ran_in_one_report_ran() {
        let mut f = FileLines::default();
        f.add(1, false);
        f.add(1, true);
        f.add(1, false);
        assert_eq!(f.hit, BTreeSet::from([1]));
        assert!(f.missed.is_empty());
    }

    #[test]
    fn lists_the_changed_files_no_test_runs() {
        let jacoco = r#"<report>
            <package name="org/x/security"><sourcefile name="Auth.java">
              <line nr="5" mi="3" ci="0"/><line nr="6" mi="3" ci="0"/></sourcefile></package>
            <package name="org/x/model"><sourcefile name="Visit.java">
              <line nr="7" mi="0" ci="3"/><line nr="8" mi="2" ci="0"/></sourcefile></package>
            </report>"#;
        let coverage = [jacoco_files(jacoco)];
        let changed = changed(&[
            ("src/main/java/org/x/security/Auth.java", &[1, 5, 6]),
            // One changed line ran: reached.
            ("src/main/java/org/x/model/Visit.java", &[7, 8]),
            // Only an import changed: nothing to run.
            ("src/main/java/org/x/model/Owner.java", &[]),
            ("src/main/java/org/x/rest/Api.java", &[3]),
        ]);
        assert_eq!(
            untested(&changed, &coverage),
            vec![
                Untested {
                    path: "src/main/java/org/x/rest/Api.java".into(),
                    reach: Reach::NotLoaded,
                },
                Untested {
                    path: "src/main/java/org/x/security/Auth.java".into(),
                    reach: Reach::LinesNotRun(vec![5, 6]),
                },
            ]
        );
    }

    #[test]
    fn a_change_to_lines_that_run_no_code_is_not_listed() {
        let lcov = "SF:src/a.rs\nDA:10,0\nend_of_record\n";
        let changed = changed(&[("src/a.rs", &[1, 2])]);
        assert!(untested(&changed, &[lcov_files(lcov)]).is_empty());
    }

    #[test]
    fn report_paths_name_repo_paths_by_whole_components() {
        assert!(names("/work/app/src/a.ts", "app/src/a.ts"));
        assert!(names("org/x/A.java", "src/main/java/org/x/A.java"));
        assert!(names(".\\src\\a.ts", "src/a.ts"));
        assert!(!names("src/ba.ts", "src/a.ts"));
        assert!(!names("", "a.ts"));
    }

    #[test]
    fn shows_lines_as_ranges() {
        assert_eq!(line_ranges(&[9, 3, 4, 5, 9]), "3–5, 9");
        assert_eq!(line_ranges(&[]), "");
    }
}

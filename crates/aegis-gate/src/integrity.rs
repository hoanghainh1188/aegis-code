//! The steps run the patch's code (build scripts, tests, conftest). The
//! last check makes sure none of it rewrote the files that were checked,
//! so what the gate passed is what goes into the pull request.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hasher};
use std::path::Path;

const DOT_GIT: &str = ".git";

/// Content fingerprint per file; `None` when it is missing or unreadable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot(BTreeMap<String, Option<(u64, u64)>>);

fn fingerprint(path: &Path) -> Option<(u64, u64)> {
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = DefaultHasher::new();
    hasher.write(&bytes);
    Some((bytes.len() as u64, hasher.finish()))
}

impl Snapshot {
    /// `files` relative to `repo`; `skip` (the coverage reports, which a
    /// step writes) are left out.
    pub fn take(repo: &Path, files: &[String], skip: &[String]) -> Self {
        Self(
            files
                .iter()
                .filter(|f| {
                    !skip
                        .iter()
                        .any(|pattern| pattern == *f || aegis_lang::path_glob(pattern, f))
                })
                .map(|f| (f.clone(), fingerprint(&repo.join(f))))
                // A linked worktree's `.git` file names the git directory
                // the host's git uses; a step must not change it (#902).
                .chain(
                    std::fs::symlink_metadata(repo.join(DOT_GIT))
                        .is_ok_and(|m| m.is_file())
                        .then(|| (DOT_GIT.to_owned(), fingerprint(&repo.join(DOT_GIT)))),
                )
                .collect(),
        )
    }

    /// Files whose content differs now.
    pub fn changed_since(&self, repo: &Path) -> Vec<String> {
        self.0
            .iter()
            .filter(|(f, before)| fingerprint(&repo.join(f)) != **before)
            .map(|(f, _)| f.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rewritten_dot_git_file_is_a_changed_file() {
        let tree = std::env::temp_dir().join(format!("aegis-integrity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tree);
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join(".git"), "gitdir: /clone/worktrees/job\n").unwrap();
        std::fs::write(tree.join("a.rs"), "fn a() {}\n").unwrap();
        let snapshot = Snapshot::take(&tree, &["a.rs".to_owned()], &[]);
        assert!(snapshot.changed_since(&tree).is_empty());
        std::fs::write(tree.join(".git"), "gitdir: ./x\n").unwrap();
        assert_eq!(snapshot.changed_since(&tree), vec![".git".to_owned()]);
        std::fs::remove_dir_all(&tree).unwrap();
    }

    #[test]
    fn snapshot_skips_files_matching_glob_patterns() {
        let repo = Path::new("/mock");
        let files = vec![
            "src/lib.rs".to_owned(),
            "TestResults/abc-123/coverage.opencover.xml".to_owned(),
            "lcov.info".to_owned(),
        ];
        let skip = vec![
            "TestResults/*/coverage.opencover.xml".to_owned(),
            "lcov.info".to_owned(),
        ];
        let snapshot = Snapshot::take(repo, &files, &skip);
        assert_eq!(
            snapshot.0.keys().cloned().collect::<Vec<_>>(),
            vec!["src/lib.rs".to_owned()]
        );
    }
}

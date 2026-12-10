//! Step 0 of design §6.1: a patch that touches dependencies must only add
//! allowed packages from the official source. Fails closed: a protected
//! build-config path, a lockfile the reader cannot read, or a manifest
//! changed without its lockfile all fail the step. A manifest the resolved
//! dependency tree covers (#80) may change alone: the gate compares the
//! trees next. In a repo of more than one profile (#71), a file the part's
//! profile does not read but another of the repo's does fails too (#200):
//! the other build may read it, and this part's check cannot.

use std::collections::BTreeSet;
use std::path::Path;

use aegis_lang::{
    LockedDependency, Profile, ViolationKind, glob_match, in_dir, join_dir,
    new_dependency_violations, read_lockfile, version_changes,
};

use crate::GateError;
use crate::dependency_policy::{
    DependencyPolicy, MajorUpgrade, ProposedDependency, Upgrade, same_package,
};
use crate::git::{self, Change};

/// Why a bug-fix cannot change a locked version, after each such change.
const LOCKED: &str = "a bug-fix keeps the locked versions; upgrades go through a CVE job (#455)";

/// Why a feature cannot change a locked version (#676).
const FEATURE_LOCKED: &str = "a feature keeps the locked versions and adds only what its plan proposed; upgrades go \
     through a CVE job (#455)";

/// What `policy` rejects in one lockfile, `before` to `after`.
pub(crate) fn lock_problems(
    policy: &DependencyPolicy,
    before: &[LockedDependency],
    after: &[LockedDependency],
    allowed: &BTreeSet<String>,
    official_source: &str,
) -> Vec<String> {
    match policy {
        DependencyPolicy::Locked => {
            new_dependency_violations(before, after, allowed, official_source)
                .into_iter()
                .map(|v| v.to_string())
                .chain(
                    version_changes(before, after)
                        .into_iter()
                        .map(|c| format!("{c}: {LOCKED}")),
                )
                .collect()
        }
        DependencyPolicy::AllowProposed(proposed) => {
            proposed_problems(proposed, before, after, allowed, official_source)
        }
        // What the upgrade pulls in comes with it; only its source is
        // checked here, its licenses and advisories by the audit (#159).
        DependencyPolicy::Upgrade(_) | DependencyPolicy::UpgradeMajor(_) => {
            let everything: BTreeSet<String> = after.iter().map(|d| d.name.clone()).collect();
            new_dependency_violations(before, after, &everything, official_source)
                .into_iter()
                .filter(|v| v.kind == ViolationKind::UnofficialSource)
                .map(|v| v.to_string())
                .collect()
        }
    }
}

/// What a feature's patch does wrong in one lockfile (#676): a new package
/// from another source, a new package neither in the allow-list nor
/// proposed at the version it is locked at, or a locked version changed.
/// Licenses and advisories are the audit's (#159), as for every policy.
fn proposed_problems(
    proposed: &[ProposedDependency],
    before: &[LockedDependency],
    after: &[LockedDependency],
    allowed: &BTreeSet<String>,
    official_source: &str,
) -> Vec<String> {
    let new = new_dependency_violations(before, after, allowed, official_source);
    let added = new.into_iter().filter_map(|v| {
        if v.kind == ViolationKind::UnofficialSource {
            return Some(v.to_string());
        }
        let d = &v.dependency;
        let named: Vec<&ProposedDependency> = proposed
            .iter()
            .filter(|p| same_package(&p.package, &d.name))
            .collect();
        if named.iter().any(|p| p.version == d.version) {
            return None;
        }
        Some(match named.first() {
            Some(p) => format!(
                "new dependency `{}@{}`: the approved plan proposed it at {}",
                d.name, d.version, p.version
            ),
            None => format!(
                "new dependency `{}@{}` is neither in the allow-list nor proposed in the \
                 approved plan",
                d.name, d.version
            ),
        })
    });
    added
        .chain(
            version_changes(before, after)
                .into_iter()
                .map(|c| format!("{c}: {FEATURE_LOCKED}")),
        )
        .collect()
}

/// The CVE job's files in this part (paths from the repo root) are as the
/// platform wrote them, every changed manifest and lockfile is one of
/// them, and the package is at its version in one of its lockfiles.
fn upgrade_problems(
    upgrade: &Upgrade,
    profile: &Profile,
    repo: &Path,
    dir: &str,
    changed: &[String],
) -> Vec<String> {
    let deps = &profile.dependencies;
    let mut problems = Vec::new();
    for path in changed {
        let shown = join_dir(dir, path);
        let dependency_file =
            matches_any(&deps.manifests, path) || matches_any(&deps.lockfiles, path);
        if dependency_file && !upgrade.files.contains_key(&shown) {
            problems.push(format!(
                "{shown}: changed beyond the platform's upgrade of `{}`",
                upgrade.package
            ));
        }
    }
    let mut found = false;
    let mut lockfiles = 0;
    for (path, expected) in upgrade
        .files
        .iter()
        .filter(|(p, _)| in_dir(dir, p).is_some())
    {
        let now = std::fs::read_to_string(repo.join(path)).unwrap_or_default();
        if &now != expected {
            problems.push(format!(
                "{path}: differs from the platform's upgrade of `{}`; the patch must keep it",
                upgrade.package
            ));
            continue;
        }
        if matches_any(&deps.lockfiles, path) {
            lockfiles += 1;
            found |= read_lockfile(profile.language, file_name(path), &now).is_ok_and(|locked| {
                locked.iter().any(|d| {
                    same_package(&d.name, &upgrade.package) && d.version == upgrade.version
                })
            });
        }
    }
    if lockfiles > 0 && !found {
        problems.push(format!(
            "no lockfile locks `{}` at {}",
            upgrade.package, upgrade.version
        ));
    }
    problems
}

/// The upgrade job's files in this part (paths from the repo root) are as
/// the pre-pass wrote them, and every changed manifest, lockfile or
/// protected build file is one of them (#753).
fn major_upgrade_problems(
    upgrade: &MajorUpgrade,
    profile: &Profile,
    repo: &Path,
    dir: &str,
    changed: &[String],
) -> Vec<String> {
    let mut problems: Vec<String> = changed
        .iter()
        .filter(|path| matters(profile, path))
        .map(|path| join_dir(dir, path))
        .filter(|shown| !upgrade.files.contains_key(shown))
        .map(|shown| {
            format!(
                "{shown}: changed beyond the platform's pre-pass (recipe `{}`)",
                upgrade.recipe
            )
        })
        .collect();
    for path in upgrade.files.keys().filter(|p| in_dir(dir, p).is_some()) {
        let now = std::fs::read_to_string(repo.join(path)).ok();
        if now.as_ref() != upgrade.files.get(path) {
            problems.push(format!(
                "{path}: differs from the platform's pre-pass (recipe `{}`); the patch must keep it",
                upgrade.recipe
            ));
        }
    }
    problems
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(crate) fn matches_any(patterns: &[String], path: &str) -> bool {
    patterns.iter().any(|p| glob_match(p, file_name(path)))
}

/// Whether the build would read `path`: a manifest, a lockfile or a
/// protected path of the profile.
fn matters(profile: &Profile, path: &str) -> bool {
    let deps = &profile.dependencies;
    matches_any(&deps.manifests, path)
        || matches_any(&deps.lockfiles, path)
        || !profile.protected_changes(&[path]).is_empty()
}

/// The other profiles of the repo, each with the directory it owns
/// (`""` for the rest of the repo).
pub(crate) type Others<'a> = [(&'a str, &'a Profile)];

/// The changed paths of the part, from the repo root, that `profile` does
/// not read but the profile of a directory holding the part does, each
/// with that profile's language (#200): `web/native/Cargo.lock` under the
/// TypeScript part `web` of a Rust repo, which the root's workspace may
/// build.
fn foreign(profile: &Profile, dir: &str, changed: &[String], others: &Others<'_>) -> Vec<String> {
    changed
        .iter()
        .filter(|p| !matters(profile, p))
        .filter_map(|p| {
            let full = join_dir(dir, p);
            let langs: Vec<String> = others
                .iter()
                .filter(|(d, o)| in_dir(d, &full).is_some_and(|rel| matters(o, rel)))
                .map(|(_, o)| o.display_name.clone())
                .collect();
            (!langs.is_empty()).then(|| format!("{full} ({})", langs.join(", ")))
        })
        .collect()
}

/// One part's patch as the dependency step checks it. `changes` and
/// `ignored` (the paths git ignores in the patched tree) are relative to
/// `dir`, the part of `repo` that `profile` owns (#71); `others` are the
/// repo's other profiles. `tree` are the `on_change` patterns of the
/// dependency tree the gate resolves after this check, if it does.
#[derive(Clone, Copy)]
pub(crate) struct DependencyCheck<'a> {
    pub profile: &'a Profile,
    pub repo: &'a Path,
    pub dir: &'a str,
    pub base: &'a str,
    pub changes: &'a [Change],
    pub ignored: &'a [String],
    pub allowed: &'a BTreeSet<String>,
    pub tree: &'a [String],
    pub others: &'a Others<'a>,
    pub policy: &'a DependencyPolicy,
}

/// `Ok(None)` when no manifest, lockfile or protected path changed;
/// `Ok(Some(Err(reason)))` when the step fails.
pub(crate) fn check(check: &DependencyCheck<'_>) -> Result<Option<Result<(), String>>, GateError> {
    let DependencyCheck {
        profile,
        repo,
        dir,
        base,
        changes,
        ignored,
        allowed,
        tree,
        others,
        policy,
    } = *check;
    let shown = |path: &str| join_dir(dir, path);
    let nested: Vec<String> = changes
        .iter()
        .filter(|c| c.gitlink)
        .map(|c| shown(&c.path))
        .collect();
    if !nested.is_empty() {
        return Ok(Some(Err(format!(
            "the patch adds or changes a submodule or nested repository: {}",
            nested.join(", ")
        ))));
    }
    // An ignored lockfile is invisible to the diff but not to the build.
    let hidden: Vec<String> = ignored
        .iter()
        .filter(|p| !p.ends_with('/') && matters(profile, p))
        .map(|p| shown(p))
        .collect();
    if !hidden.is_empty() {
        return Ok(Some(Err(format!(
            "git ignores files the build reads: {}",
            hidden.join(", ")
        ))));
    }
    let changed: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
    let changed = changed.as_slice();
    // An upgrade job's pre-pass may write protected build files (a
    // wrapper, a toolchain file); it alone may, and it is checked below.
    let protected: Vec<String> = profile
        .protected_changes(changed)
        .into_iter()
        .filter(|p| match policy {
            DependencyPolicy::UpgradeMajor(u) => !u.files.contains_key(&shown(p)),
            _ => true,
        })
        .collect();
    if !protected.is_empty() {
        return Ok(Some(Err(format!(
            "the patch changes protected build configuration: {}",
            protected
                .iter()
                .map(|p| shown(p))
                .collect::<Vec<_>>()
                .join(", ")
        ))));
    }
    let foreign = foreign(profile, dir, changed, others);
    if !foreign.is_empty() {
        return Ok(Some(Err(format!(
            "the patch changes build files another profile of the repo reads, which this part's \
             check cannot read: {}; declare their directory as a part of its own to change them",
            foreign.join(", ")
        ))));
    }
    // Before the early return below: a patch that undid the upgrade
    // changes no lockfile, and must fail all the same.
    let upgrade = match policy {
        DependencyPolicy::Upgrade(u) => upgrade_problems(u, profile, repo, dir, changed),
        DependencyPolicy::UpgradeMajor(u) => major_upgrade_problems(u, profile, repo, dir, changed),
        DependencyPolicy::Locked | DependencyPolicy::AllowProposed(_) => vec![],
    };
    if !upgrade.is_empty() {
        return Ok(Some(Err(upgrade.join("\n"))));
    }
    let deps = &profile.dependencies;
    let lockfiles: Vec<&String> = changed
        .iter()
        .filter(|p| matches_any(&deps.lockfiles, p))
        .collect();
    let manifests: Vec<&String> = changed
        .iter()
        .filter(|p| matches_any(&deps.manifests, p) && !matches_any(&deps.lockfiles, p))
        .collect();
    if lockfiles.is_empty() && manifests.is_empty() {
        return Ok(None);
    }
    // Every build file an upgrade job changed is one its pre-pass wrote,
    // as it wrote it (checked above): what they declare is the approved
    // recipe's, sources included. Advisories and licenses are the audit's.
    if matches!(policy, DependencyPolicy::UpgradeMajor(_)) {
        return Ok(Some(Ok(())));
    }
    if lockfiles.is_empty() && manifests.iter().all(|p| matches_any(tree, p)) {
        return Ok(Some(Ok(())));
    }
    if lockfiles.is_empty() {
        return Ok(Some(Err(format!(
            "{} changed but no lockfile did, so the new dependencies cannot be checked",
            manifests
                .iter()
                .map(|s| shown(s))
                .collect::<Vec<_>>()
                .join(", ")
        ))));
    }
    let mut problems = Vec::new();
    for path in lockfiles {
        let name = file_name(path);
        let full = shown(path);
        let path = &full;
        let Ok(after) = std::fs::read_to_string(repo.join(path)) else {
            problems.push(format!("{path}: removed or unreadable"));
            continue;
        };
        let read = |text: &str| read_lockfile(profile.language, name, text);
        // A lockfile the base does not have locks nothing yet.
        let before = match git::show(repo, base, path)? {
            Some(text) => read(&text),
            None => Ok(vec![]),
        };
        let (before, after) = match (before, read(&after)) {
            (Ok(b), Ok(a)) => (b, a),
            (Err(e), _) | (_, Err(e)) => {
                problems.push(format!("{path}: {e}"));
                continue;
            }
        };
        problems.extend(
            lock_problems(policy, &before, &after, allowed, &deps.official_source)
                .into_iter()
                .map(|v| format!("{path}: {v}")),
        );
    }
    Ok(Some(if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }))
}

#[cfg(test)]
mod tests {
    use aegis_lang::{Language, Profiles};

    use super::*;

    fn profile(language: Language) -> Profile {
        Profiles::builtin().unwrap().get(language).unwrap().clone()
    }

    #[test]
    fn a_build_file_of_a_profile_holding_the_part_is_foreign() {
        let (rust, ts, py) = (
            profile(Language::Rust),
            profile(Language::TypeScript),
            profile(Language::Python),
        );
        let changed = |paths: &[&str]| paths.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        // `web/py` holds none of the part's files: the gate gives them to
        // that deeper part.
        let others: Vec<(&str, &Profile)> = vec![("", &rust), ("web/py", &py)];
        assert_eq!(
            foreign(
                &ts,
                "web",
                &changed(&[
                    "native/Cargo.lock",
                    "native/.cargo/config.toml",
                    "package-lock.json",
                    "src/app.ts",
                ]),
                &others,
            ),
            [
                "web/native/Cargo.lock (Rust)",
                "web/native/.cargo/config.toml (Rust)"
            ]
        );
        // Python owns only `web/py`: a requirements file beside it is not
        // its. The root's toolchain file is protected wherever it is.
        assert_eq!(
            foreign(
                &ts,
                "web",
                &changed(&["requirements.txt", "rust-toolchain.toml"]),
                &others
            ),
            ["web/rust-toolchain.toml (Rust)"]
        );
    }
}

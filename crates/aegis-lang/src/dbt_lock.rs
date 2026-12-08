//! dbt's `package-lock.yml` reader (#777), as `dbt deps` writes it since
//! dbt 1.7: one entry per package, from the dbt Hub (`package`), a git
//! repository (`git`, `private`), a tarball or a directory of the repo
//! (`local`). Anything else is an error rather than a package skipped.

use serde::Deserialize;

use crate::pnpm_lock::{invalid, parse_yaml};
use crate::python_lock::in_repo;
use crate::{LangError, LockedDependency};

const FILE: &str = "package-lock.yml";

/// Where a Hub package comes from. It is not the Python profile's official
/// source, so a new Hub package is a new dependency from another source.
pub const DBT_HUB: &str = "https://hub.getdbt.com";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    #[serde(default)]
    packages: Vec<Entry>,
    #[allow(dead_code)]
    sha1_hash: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: Option<String>,
    package: Option<String>,
    version: Option<String>,
    git: Option<String>,
    private: Option<String>,
    provider: Option<String>,
    revision: Option<String>,
    subdirectory: Option<String>,
    tarball: Option<String>,
    local: Option<String>,
    #[allow(dead_code)]
    #[serde(rename = "warn-unpinned")]
    warn_unpinned: Option<bool>,
}

pub(crate) fn package_lock(text: &str) -> Result<Vec<LockedDependency>, LangError> {
    let lock: Option<Lock> = parse_yaml(FILE, text)?;
    lock.map_or(Ok(vec![]), |l| l.packages.into_iter().map(entry).collect())
}

fn entry(e: Entry) -> Result<LockedDependency, LangError> {
    let err = |m: String| invalid(FILE, m);
    let label = e
        .name
        .clone()
        .or_else(|| e.package.clone())
        .unwrap_or_else(|| "?".to_owned());
    let kinds = [&e.package, &e.git, &e.private, &e.tarball, &e.local]
        .iter()
        .filter(|k| k.is_some())
        .count();
    if kinds != 1 {
        return Err(err(format!(
            "package `{label}`: needs exactly one of package, git, private, tarball or local"
        )));
    }
    let revision = |kind: &str| {
        e.revision
            .clone()
            .ok_or_else(|| err(format!("{kind} package `{label}`: no revision")))
    };
    let with_subdirectory = |source: String| match &e.subdirectory {
        Some(sub) => format!("{source}#subdirectory={sub}"),
        None => source,
    };
    let (name, version, source) = if let Some(package) = &e.package {
        let version = e
            .version
            .clone()
            .ok_or_else(|| err(format!("package `{package}`: no version")))?;
        (package.clone(), version, DBT_HUB.to_owned())
    } else if let Some(url) = &e.git {
        let name = e.name.clone().unwrap_or_else(|| url.clone());
        (
            name,
            revision("git")?,
            with_subdirectory(format!("git+{url}")),
        )
    } else if let Some(repo) = &e.private {
        let name = e.name.clone().unwrap_or_else(|| repo.clone());
        let provider = e.provider.as_deref().unwrap_or("github");
        let source = with_subdirectory(format!("private+{provider}:{repo}"));
        (name, revision("private")?, source)
    } else if let Some(url) = &e.tarball {
        let name = e.name.clone().unwrap_or_else(|| url.clone());
        (name, String::new(), url.clone())
    } else {
        let path = e.local.clone().unwrap_or_default();
        if !in_repo(&path) {
            return Err(err(format!(
                "local package `{label}`: `{path}` is outside the repo"
            )));
        }
        let name = e.name.clone().unwrap_or_else(|| path.clone());
        (name, String::new(), format!("local:{path}"))
    };
    Ok(LockedDependency {
        name,
        version,
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dep(name: &str, version: &str, source: &str) -> LockedDependency {
        LockedDependency {
            name: name.into(),
            version: version.into(),
            source: source.into(),
        }
    }

    #[test]
    fn reads_what_dbt_deps_writes() {
        let text = "packages:
  - name: dbt_utils
    package: dbt-labs/dbt_utils
    version: 1.3.0
  - name: audit_helper
    git: https://github.com/dbt-labs/dbt-audit-helper.git
    revision: 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567
    subdirectory: helper
  - name: internal
    private: acme/dbt-internal
    revision: v2.1.0
  - name: vendored
    tarball: https://example.com/vendored-1.0.tar.gz
  - name: shared
    local: packages/shared
sha1_hash: 226ae69cdfbc9367e2aa2c472b01f99dbce11de0
";
        assert_eq!(
            package_lock(text).unwrap(),
            [
                dep("dbt-labs/dbt_utils", "1.3.0", DBT_HUB),
                dep(
                    "audit_helper",
                    "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567",
                    "git+https://github.com/dbt-labs/dbt-audit-helper.git#subdirectory=helper"
                ),
                dep("internal", "v2.1.0", "private+github:acme/dbt-internal"),
                dep("vendored", "", "https://example.com/vendored-1.0.tar.gz"),
                dep("shared", "", "local:packages/shared"),
            ]
        );
    }

    #[test]
    fn an_unquoted_version_is_read_as_written() {
        let text = "packages:\n  - package: a/b\n    version: 1.10\n";
        assert_eq!(package_lock(text).unwrap(), [dep("a/b", "1.10", DBT_HUB)]);
    }

    #[test]
    fn an_empty_lock_locks_nothing() {
        assert_eq!(package_lock("").unwrap(), []);
        assert_eq!(package_lock("packages: []\nsha1_hash: abc\n").unwrap(), []);
    }

    #[test]
    fn anything_unexpected_is_an_error() {
        for (text, wanted) in [
            ("packages:\n  - package: a/b\n", "no version"),
            ("packages:\n  - git: https://x/y.git\n", "no revision"),
            (
                "packages:\n  - package: a/b\n    version: 1.0.0\n    git: https://x/y.git\n",
                "exactly one",
            ),
            ("packages:\n  - local: ../outside\n", "outside the repo"),
            ("packages:\n  - name: x\n    hub: a/b\n", "hub"),
            (
                "packages:\n  - &a\n    package: a/b\n    version: 1.0.0\n",
                "",
            ),
        ] {
            let err = package_lock(text).unwrap_err().to_string();
            assert!(err.contains(wanted), "{text}: {err}");
        }
    }
}

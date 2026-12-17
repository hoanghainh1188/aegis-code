//! One part of a repo's settings (`repos.config`), read the same way
//! wherever the server needs it (#878). A part that is absent takes its
//! default; one that is there but does not read is an error the caller
//! decides on: fall back to a safe value with a warning ([`or_warn`]), or
//! refuse what it was asked to do. Before, each reader had its own small
//! struct and fell back to a default without a word.
//!
//! The whole settings are not read here: `repos.config` also holds the
//! server's own sections (`apm`, `apm_anomaly`), which
//! [`aegis_lifecycle::RepoSettings`] does not know.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, PoisonError};

use aegis_store::Repo;
use serde::de::DeserializeOwned;

/// Warnings remembered before the set starts over: a bound on what a
/// long-running server keeps.
const REMEMBERED: usize = 4_096;

/// What was warned about, so each broken part of each repo is logged
/// once: by repo, part and the part's text, so a fix that is broken in
/// another way is logged again.
static WARNED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// A part of a repo's settings that is there but does not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    /// The repo's slug.
    pub repo: String,
    /// The part, as `feature_lane` or `apm_anomaly.report_to`.
    pub part: String,
    /// Why it does not read.
    pub error: String,
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "repo `{}`: `{}` does not read: {}",
            self.repo, self.part, self.error
        )
    }
}

impl std::error::Error for Unreadable {}

/// The part of `repo`'s settings at `path` (`["feature_lane"]`,
/// `["apm_anomaly", "report_to"]`): `None` when it is absent (or null), an
/// error when it is there but is not a `T`, or a key on the way is not a
/// table.
pub fn part<T: DeserializeOwned>(repo: &Repo, path: &[&str]) -> Result<Option<T>, Unreadable> {
    let unreadable = |error: String| Unreadable {
        repo: repo.slug.clone(),
        part: path.join("."),
        error,
    };
    let mut value = &repo.config;
    for (i, key) in path.iter().enumerate() {
        match value {
            serde_json::Value::Null => return Ok(None),
            serde_json::Value::Object(table) => match table.get(*key) {
                None => return Ok(None),
                Some(inner) => value = inner,
            },
            _ => {
                let at = if i == 0 {
                    "the settings are".to_owned()
                } else {
                    format!("`{}` is", path[..i].join("."))
                };
                return Err(unreadable(format!("{at} not a table")));
            }
        }
    }
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value(value.clone())
        .map(Some)
        .map_err(|e| unreadable(e.to_string()))
}

/// What `read` gave, or `fallback` with a warning naming the repo, the
/// part and what the fallback means (`then`): once per repo and broken
/// part, not on every read.
pub fn or_warn<T>(read: Result<T, Unreadable>, fallback: T, then: &str) -> T {
    match read {
        Ok(value) => value,
        Err(why) => {
            if first_time(&why) {
                tracing::warn!(
                    repo = %why.repo,
                    part = %why.part,
                    error = %why.error,
                    "a repo setting does not read; {then}"
                );
            }
            fallback
        }
    }
}

/// Whether `why` was not warned about yet, remembering it.
fn first_time(why: &Unreadable) -> bool {
    let mut hasher = DefaultHasher::new();
    (&why.repo, &why.part, &why.error).hash(&mut hasher);
    let key = hasher.finish();
    let mut warned = WARNED.lock().unwrap_or_else(PoisonError::into_inner);
    let warned = warned.get_or_insert_with(HashSet::new);
    if warned.len() >= REMEMBERED {
        warned.clear();
    }
    warned.insert(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn repo(slug: &str, config: serde_json::Value) -> Repo {
        Repo {
            id: aegis_store::RepoId(1),
            slug: slug.into(),
            url: String::new(),
            default_branch: "main".into(),
            language: "rust".into(),
            mode: aegis_store::ModeName::POC,
            max_concurrent_jobs: 1,
            config,
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            tenant_id: aegis_store::TenantId::DEFAULT,
        }
    }

    #[test]
    fn an_absent_part_is_none_and_a_present_one_reads() {
        let r = repo("a", json!({ "x": { "y": 2 } }));
        assert_eq!(part::<u32>(&r, &["x", "y"]), Ok(Some(2)));
        assert_eq!(part::<u32>(&r, &["x", "z"]), Ok(None));
        assert_eq!(part::<u32>(&r, &["w", "y"]), Ok(None));
        assert_eq!(
            part::<u32>(&repo("a", json!({ "x": null })), &["x"]),
            Ok(None)
        );
        assert_eq!(
            part::<u32>(&repo("a", serde_json::Value::Null), &["x"]),
            Ok(None)
        );
    }

    #[test]
    fn a_part_that_does_not_read_is_an_error_naming_repo_and_part() {
        let r = repo("acme", json!({ "x": { "y": "two" }, "s": 3 }));
        let err = part::<u32>(&r, &["x", "y"]).unwrap_err();
        assert_eq!((err.repo.as_str(), err.part.as_str()), ("acme", "x.y"));
        assert!(
            err.to_string()
                .starts_with("repo `acme`: `x.y` does not read"),
            "{err}"
        );
        let err = part::<u32>(&r, &["s", "t"]).unwrap_err();
        assert!(err.error.contains("`s` is not a table"), "{err}");
        let err = part::<u32>(&repo("acme", json!([])), &["x"]).unwrap_err();
        assert!(err.error.contains("the settings are not a table"), "{err}");
    }

    #[test]
    fn each_broken_part_is_warned_about_once() {
        let why = |error: &str| Unreadable {
            repo: "warned-once".into(),
            part: "p".into(),
            error: error.into(),
        };
        assert!(first_time(&why("first")));
        assert!(!first_time(&why("first")));
        assert!(first_time(&why("broken another way")));
    }

    #[test]
    fn or_warn_falls_back_only_when_the_part_does_not_read() {
        let bad: Result<u32, _> = Err(Unreadable {
            repo: "r".into(),
            part: "p".into(),
            error: "e".into(),
        });
        assert_eq!(or_warn(bad, 7, "using 7"), 7);
        assert_eq!(or_warn(Ok(3), 7, "using 7"), 3);
    }

    /// What the log got while `f` ran, on this thread.
    fn logged(f: impl FnOnce()) -> String {
        #[derive(Clone, Default)]
        struct Buf(std::sync::Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let out = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || out.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, f);
        let text = buf.0.lock().unwrap().clone();
        String::from_utf8(text).unwrap()
    }

    #[test]
    fn a_broken_part_is_logged_with_its_repo_not_silently_defaulted() {
        let r = repo("logged-repo", json!({ "x": "not a number" }));
        let log = logged(|| {
            assert_eq!(or_warn(part::<u32>(&r, &["x"]), None, "using none"), None);
            assert_eq!(or_warn(part::<u32>(&r, &["x"]), None, "using none"), None);
        });
        assert_eq!(log.matches("WARN").count(), 1, "{log}");
        assert!(
            log.contains("logged-repo") && log.contains("part=x") && log.contains("using none"),
            "{log}"
        );
    }
}

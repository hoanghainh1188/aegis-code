//! What a delivery asks for. Only the fields needed are read, and only to
//! build the job's `issue_ref` from names and numbers checked here: the
//! issue's title, body and comments are untrusted (design §7) and stay out
//! of the job; the worker reads the issue itself.

use aegis_store::WebhookSource;
use serde::Deserialize;

mod azure_devops;
mod bitbucket;
mod bitbucket_dc;
mod github;
mod gitlab;

pub use azure_devops::azure_devops;
use azure_devops::without_user;
pub use bitbucket::bitbucket;
pub use bitbucket_dc::bitbucket_dc;
pub use github::github;
pub use gitlab::gitlab;

/// The longest `issue_ref` built, as the internal API allows.
const MAX_ISSUE_REF_LEN: usize = 256;

/// A job a delivery asks for, before its repo is looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// The repository's web URL, to find it in `repos`.
    pub repo_url: String,
    pub issue_ref: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// The trigger label was put on an issue. `author`: who opened the issue.
    Issue { author: Option<String> },
    /// `<label>-upgrade:<recipe>` was put on an issue by `sender` (#815):
    /// an `upgrade` job running the repo's approved recipe `recipe`, if
    /// `sender` can write to the repo. `author`: who opened the issue.
    Upgrade {
        recipe: String,
        sender: String,
        author: Option<String>,
    },
    /// CI failed on `branch`; a job only if it is the repo's default one.
    CiFailure { branch: String },
    /// A review round asked for on the agent's open PR `pr_url` (#244):
    /// changes requested, or `/aegis fix` in a comment, by `sender`, whose
    /// right to write is checked before a job is made.
    ReviewRound { pr_url: String, sender: String },
    /// An agent PR (`agent/*`) was merged (#456): extract `merged_pr` and
    /// `review_lesson` memories for its repository. `head_sha`: the commit
    /// its branch was at, in full, when the forge says (#702): the PRs
    /// stacked on it are moved off it.
    PrMerged {
        pr_url: String,
        head_sha: Option<String>,
    },
    /// An agent PR (`agent/*`) was closed without being merged (#657): what
    /// its reviewers said becomes a `rejected_pattern` memory.
    PrClosed { pr_url: String },
    /// An issue was closed as done by `closer` (#657): a diagnosis the
    /// diagnosis lane wrote back to it, not followed by a code fix, is kept
    /// as a `confirmed_diagnosis` memory if `closer` can write to the repo.
    IssueClosed { closer: String },
    /// A push to `branch` (#660): the repo's runbooks and business rules
    /// are synced if it is its default branch.
    Push { branch: String },
    /// `/aegis approve [mode=…]` in a comment on an open issue by `sender`
    /// (#675, #677): the issue's plan waiting for approval is approved if
    /// `sender` can write to the repo, to be delivered as `mode` says or as
    /// the plan recommends.
    Approve {
        sender: String,
        mode: Option<String>,
    },
    /// `/aegis revise <feedback>` in a comment on an open issue by `sender`
    /// (#677): the issue's plan is sent back with `feedback`, everything
    /// after the command, if `sender` can write to the repo.
    Revise { sender: String, feedback: String },
    /// `/aegis fix` in a comment on an open issue by `sender` (#706): if
    /// the issue holds an error spike's report the platform opened, the
    /// spike is fixed in the code when `sender` can write to the repo.
    FixSpike { sender: String },
}

/// What follows the trigger label in a label that asks for an upgrade
/// (#815): `aegis-upgrade:<recipe>` for the label `aegis`.
pub const UPGRADE_LABEL_SUFFIX: &str = "-upgrade:";

/// The recipe `name` names, if it is a label asking for an upgrade under
/// the trigger label `label`. Only the label's name is read: never the
/// issue's title or body.
pub fn upgrade_recipe<'n>(name: &'n str, label: &str) -> Option<&'n str> {
    name.strip_prefix(label)?.strip_prefix(UPGRADE_LABEL_SUFFIX)
}

/// A recipe name as a ref holds it: no leading `-`, no space, nothing but
/// `[A-Za-z0-9._+-]`, at most 64 characters.
fn plain_recipe(name: &str) -> Result<String, Skip> {
    let plain = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    if plain {
        Ok(name.to_owned())
    } else {
        Err(ignored("an upgrade label whose recipe is not a plain name"))
    }
}

/// The command that asks for a review round in a comment on a PR.
pub const FIX_COMMAND: &str = "/aegis fix";

/// The command that approves a feature's plan in a comment on its issue
/// (#675, ADR 0019), with `mode=integration_pr|stacked_prs` after it on
/// its line to choose the delivery (#677).
pub const APPROVE_COMMAND: &str = "/aegis approve";

/// The command that sends a feature's plan back with feedback (#677).
pub const REVISE_COMMAND: &str = "/aegis revise";

/// Whether a line of `body` is `command`, alone or followed by a space.
fn has_command(body: &str, command: &str) -> bool {
    body.lines().any(|line| {
        let line = line.trim();
        line == command
            || line
                .strip_prefix(command)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    })
}

/// Whether a line of `body` is [`FIX_COMMAND`], alone or followed by a
/// space.
fn asks_for_fix(body: &str) -> bool {
    has_command(body, FIX_COMMAND)
}

/// Whether a line of `body` is [`APPROVE_COMMAND`], alone or followed by a
/// space.
fn asks_to_approve(body: &str) -> bool {
    has_command(body, APPROVE_COMMAND)
}

/// What follows `command` in `body`: the rest of its line, then the lines
/// after it, trimmed. `None` when no line starts with it.
fn after_command<'a>(body: &'a str, command: &str) -> Option<&'a str> {
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let start = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(command)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            let from = offset + start + command.len();
            return Some(body[from..].trim());
        }
        offset += line.len();
    }
    None
}

/// The `mode=` an approval names on its line, if any.
fn approve_mode(body: &str) -> Option<String> {
    let rest = after_command(body, APPROVE_COMMAND)?;
    let line = rest.lines().next().unwrap_or("");
    line.split_whitespace()
        .find_map(|w| w.strip_prefix("mode="))
        .map(|m| m.chars().take(40).collect())
}

/// The feedback of a `/aegis revise` comment; `None` when it has none.
fn revise_feedback(body: &str) -> Option<String> {
    after_command(body, REVISE_COMMAND)
        .filter(|f| !f.is_empty())
        .map(ToOwned::to_owned)
}

/// Why a delivery asks for nothing, or cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skip {
    Ignored(String),
    Malformed(String),
}

fn ignored(why: impl Into<String>) -> Skip {
    Skip::Ignored(why.into())
}

/// The `action` of a GitHub delivery, read alone to pick how to read the
/// rest.
fn body_action(body: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct Action {
        action: String,
    }
    serde_json::from_slice::<Action>(body)
        .ok()
        .map(|a| a.action)
}

fn parse<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, Skip> {
    serde_json::from_slice(body).map_err(|e| Skip::Malformed(e.to_string()))
}

/// Letters, digits, `-`, `_`, `.`: an owner, group or repository name.
fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// `owner/name` on GitHub, `group/sub/project` on GitLab.
fn checked_path(path: &str, max_parts: usize) -> Result<&str, Skip> {
    let parts: Vec<&str> = path.split('/').collect();
    if (2..=max_parts).contains(&parts.len()) && parts.iter().all(|p| plain_name(p)) {
        Ok(path)
    } else {
        Err(Skip::Malformed(format!(
            "`{path}` is not a repository path"
        )))
    }
}

fn checked_ref(issue_ref: String) -> Result<String, Skip> {
    if issue_ref.len() <= MAX_ISSUE_REF_LEN {
        Ok(issue_ref)
    } else {
        Err(Skip::Malformed("the repository path is too long".into()))
    }
}

/// The repo a delivery names (`repository.html_url` on GitHub,
/// `project.web_url` on GitLab), to match a delivery that made no job to
/// its repo (#331). Read only from a delivery that verified.
pub fn repo_url(source: WebhookSource, body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let pointer = match source {
        // Its payloads name a repository by key and slug only.
        WebhookSource::BitbucketDc => return None,
        WebhookSource::AzureDevops => {
            let url = [
                "/resource/pullRequest/repository/remoteUrl",
                "/resource/repository/remoteUrl",
            ]
            .iter()
            .find_map(|p| value.pointer(p)?.as_str())?;
            let url = without_user(url);
            return (url.len() <= MAX_ISSUE_REF_LEN).then_some(url);
        }
        WebhookSource::Gitlab => "/project/web_url",
        WebhookSource::Bitbucket => "/repository/links/html/href",
        WebhookSource::Github
        | WebhookSource::Jira
        | WebhookSource::Backlog
        | WebhookSource::Jsm
        | WebhookSource::Servicenow => "/repository/html_url",
    };
    let url = value.pointer(pointer)?.as_str()?;
    (url.len() <= MAX_ISSUE_REF_LEN).then(|| url.to_owned())
}

/// `sha` if it names a commit in full (SHA-1 or SHA-256), lowercased.
fn full_sha(sha: Option<String>) -> Option<String> {
    sha.map(|s| s.to_ascii_lowercase())
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A push, on GitHub and GitLab alike: the ref it moved.
#[derive(Debug, Deserialize)]
struct PushRef {
    #[serde(rename = "ref")]
    pushed: String,
    /// The commit the ref is at now; all zeros when the push deleted it.
    #[serde(default)]
    after: Option<String>,
}

impl PushRef {
    /// The branch it moved, not deleted.
    fn branch(&self) -> Result<String, Skip> {
        if self
            .after
            .as_deref()
            .is_some_and(|after| !after.is_empty() && after.bytes().all(|b| b == b'0'))
        {
            return Err(ignored("a push that deleted a branch"));
        }
        pushed_branch(&self.pushed)
    }
}

/// The branch a push moved; `None` for a tag.
fn pushed_branch(pushed: &str) -> Result<String, Skip> {
    pushed
        .strip_prefix("refs/heads/")
        .filter(|b| !b.is_empty() && b.len() <= MAX_ISSUE_REF_LEN)
        .map(ToOwned::to_owned)
        .ok_or_else(|| ignored("a push of a tag, not a branch"))
}

/// Deliveries the forges' tests share.
#[cfg(test)]
mod fixtures {
    use serde_json::json;

    pub(super) fn pull(state: &str, head: &str) -> serde_json::Value {
        json!({ "number": 100, "html_url": "https://github.com/bot/demo/pull/100",
                "state": state, "head": { "ref": head } })
    }

    pub(super) fn repo() -> serde_json::Value {
        json!({ "full_name": "bot/demo", "html_url": "https://github.com/bot/demo" })
    }

    pub(super) fn person() -> serde_json::Value {
        json!({ "login": "lan", "type": "User" })
    }

    pub(super) fn az_pull(status: &str, branch: &str) -> serde_json::Value {
        json!({
            "pullRequestId": 12, "status": status,
            "sourceRefName": format!("refs/heads/{branch}"),
            "targetRefName": "refs/heads/main",
            "repository": {
                "name": "cart", "project": { "name": "Shop" },
                "remoteUrl": "https://acme@dev.azure.com/acme/Shop/_git/cart"
            }
        })
    }

    pub(super) fn dc_event(
        comment: Option<&str>,
        state: &str,
        branch: &str,
        actor: &str,
    ) -> Vec<u8> {
        let repo = json!({ "slug": "cart", "project": { "key": "PAY" } });
        json!({
            "eventKey": "pr:comment:added",
            "actor": { "slug": "lan", "type": actor },
            "pullRequest": {
                "id": 12, "state": state,
                "fromRef": { "displayId": branch, "repository": repo },
                "toRef": { "displayId": "main", "repository": repo },
                "links": { "self": [{ "href": "https://git.acme.example/projects/PAY/repos/cart/pull-requests/12" }] }
            },
            "comment": comment.map(|text| json!({ "text": text })),
        })
        .to_string()
        .into_bytes()
    }

    pub(super) fn bitbucket_event(
        comment: Option<&str>,
        state: &str,
        branch: &str,
        actor: &str,
    ) -> Vec<u8> {
        json!({
            "actor": { "uuid": "{42}", "type": actor },
            "pullrequest": {
                "id": 7, "state": state,
                "source": { "branch": { "name": branch } },
                "links": { "html": { "href": "https://bitbucket.org/acme/app/pull-requests/7" } }
            },
            "repository": {
                "full_name": "acme/app",
                "links": { "html": { "href": "https://bitbucket.org/acme/app" } }
            },
            "comment": comment.map(|raw| json!({ "content": { "raw": raw } })),
        })
        .to_string()
        .into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::azure_devops::AZURE_UPDATED;
    use super::*;
    use crate::webhook::events::fixtures::*;
    use serde_json::json;

    #[test]
    fn merged_agent_pr_or_mr_triggers_memory_extraction() {
        let gh_merged = json!({
            "action": "closed",
            "pull_request": {
                "number": 42,
                "html_url": "https://github.com/bot/demo/pull/42",
                "state": "closed",
                "merged": true,
                "head": { "ref": "agent/demo-12", "sha": "AB".repeat(20) }
            },
            "repository": repo()
        })
        .to_string()
        .into_bytes();
        let wanted = github("pull_request", &gh_merged, "aegis").unwrap();
        assert_eq!(
            wanted.kind,
            Kind::PrMerged {
                pr_url: "https://github.com/bot/demo/pull/42".into(),
                head_sha: Some("ab".repeat(20)),
            }
        );

        let gh_unmerged = json!({
            "action": "closed",
            "pull_request": {
                "number": 42,
                "html_url": "https://github.com/bot/demo/pull/42",
                "state": "closed",
                "merged": false,
                "head": { "ref": "agent/demo-12" }
            },
            "repository": repo()
        })
        .to_string()
        .into_bytes();
        assert_eq!(
            github("pull_request", &gh_unmerged, "aegis").unwrap().kind,
            Kind::PrClosed {
                pr_url: "https://github.com/bot/demo/pull/42".into()
            }
        );

        let gl_merged = json!({
            "project": {
                "path_with_namespace": "group/app",
                "web_url": "https://gitlab.com/group/app"
            },
            "object_attributes": {
                "iid": 9,
                "url": "https://gitlab.com/group/app/-/merge_requests/9",
                "state": "merged",
                "action": "merge",
                "source_branch": "agent/app-9",
                "last_commit": { "id": "c0ffee".repeat(4) }
            }
        })
        .to_string()
        .into_bytes();
        let wanted = gitlab("Merge Request Hook", &gl_merged, "aegis").unwrap();
        assert_eq!(
            wanted.kind,
            Kind::PrMerged {
                pr_url: "https://gitlab.com/group/app/-/merge_requests/9".into(),
                head_sha: None,
            }
        );
    }

    #[test]
    fn only_a_full_commit_id_is_a_merged_head() {
        assert_eq!(full_sha(Some("AB".repeat(20))), Some("ab".repeat(20)));
        assert_eq!(full_sha(Some("0f".repeat(32))), Some("0f".repeat(32)));
        assert_eq!(full_sha(Some("abc1234".into())), None);
        assert_eq!(full_sha(Some("zz".repeat(20))), None);
        assert_eq!(full_sha(None), None);
    }

    #[test]
    fn a_push_that_deletes_a_branch_moves_nothing() {
        let body = |after: &str| {
            json!({
                "ref": "refs/heads/agent/demo-12",
                "after": after,
                "repository": repo()
            })
            .to_string()
            .into_bytes()
        };
        assert!(github("push", &body(&"0".repeat(40)), "aegis").is_err());
        let moved = github("push", &body(&"1".repeat(40)), "aegis").unwrap();
        assert_eq!(
            moved.kind,
            Kind::Push {
                branch: "agent/demo-12".into()
            }
        );
    }

    #[test]
    fn an_agent_pr_closed_unmerged_on_any_forge_is_a_rejection() {
        let gl_closed = json!({
            "project": {
                "path_with_namespace": "group/app",
                "web_url": "https://gitlab.com/group/app"
            },
            "object_attributes": {
                "iid": 9,
                "url": "https://gitlab.com/group/app/-/merge_requests/9",
                "state": "closed",
                "action": "close",
                "source_branch": "agent/app-9"
            }
        });
        let wanted = gitlab("Merge Request Hook", gl_closed.to_string().as_bytes(), "x").unwrap();
        assert_eq!(
            wanted.kind,
            Kind::PrClosed {
                pr_url: "https://gitlab.com/group/app/-/merge_requests/9".into()
            }
        );
        let mut reopened = gl_closed.clone();
        reopened["object_attributes"]["action"] = json!("reopen");
        reopened["object_attributes"]["state"] = json!("opened");
        assert!(matches!(
            gitlab("Merge Request Hook", reopened.to_string().as_bytes(), "x"),
            Err(Skip::Ignored(_))
        ));

        let declined = bitbucket(
            "pullrequest:rejected",
            &bitbucket_event(None, "DECLINED", "agent/web-1", "user"),
        )
        .unwrap();
        assert!(matches!(declined.kind, Kind::PrClosed { .. }));

        let declined = bitbucket_dc(
            "pr:declined",
            &dc_event(None, "DECLINED", "agent/web-1", "NORMAL"),
        )
        .unwrap();
        assert!(matches!(declined.kind, Kind::PrClosed { .. }));
        // Not the agent's branch: nothing.
        assert!(matches!(
            bitbucket_dc(
                "pr:declined",
                &dc_event(None, "DECLINED", "fix/x", "NORMAL")
            ),
            Err(Skip::Ignored(_))
        ));

        let abandoned = json!({ "resource": az_pull("abandoned", "agent/cart-1") });
        let wanted = azure_devops(AZURE_UPDATED, abandoned.to_string().as_bytes()).unwrap();
        assert!(matches!(wanted.kind, Kind::PrClosed { .. }));
        let active = json!({ "resource": az_pull("active", "agent/cart-1") });
        assert!(matches!(
            azure_devops(AZURE_UPDATED, active.to_string().as_bytes()),
            Err(Skip::Ignored(_))
        ));
    }
}

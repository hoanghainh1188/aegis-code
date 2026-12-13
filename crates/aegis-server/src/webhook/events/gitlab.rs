//! GitLab deliveries (#168): issue and merge request hooks, notes,
//! pipelines, pushes.
use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
struct GitlabPush {
    #[serde(flatten)]
    pushed: PushRef,
    project: GitlabProject,
}

#[derive(Debug, Deserialize)]
struct GitlabProject {
    path_with_namespace: String,
    web_url: String,
}

#[derive(Debug, Deserialize)]
struct Titled {
    title: String,
}

#[derive(Debug, Deserialize)]
struct GitlabIssueHook {
    project: GitlabProject,
    object_attributes: GitlabIssue,
    #[serde(default)]
    changes: GitlabChanges,
    #[serde(default)]
    user: Option<GitlabUser>,
}

#[derive(Debug, Deserialize)]
struct GitlabIssue {
    iid: u64,
    #[serde(default)]
    author_id: Option<u64>,
    #[serde(default)]
    action: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct GitlabChanges {
    labels: Option<LabelChange>,
}

#[derive(Debug, Deserialize)]
struct LabelChange {
    #[serde(default)]
    previous: Vec<Titled>,
    #[serde(default)]
    current: Vec<Titled>,
}

#[derive(Debug, Deserialize)]
struct GitlabPipelineHook {
    project: GitlabProject,
    object_attributes: Pipeline,
}

#[derive(Debug, Deserialize)]
struct Pipeline {
    id: u64,
    #[serde(rename = "ref")]
    branch: String,
    #[serde(default)]
    tag: bool,
    status: String,
    #[serde(default)]
    source: Option<String>,
}

/// GitLab subgroups nest up to 20 deep.
const MAX_GITLAB_PARTS: usize = 21;

#[derive(Debug, Deserialize)]
struct GitlabNoteHook {
    project: GitlabProject,
    user: GitlabUser,
    object_attributes: GitlabNote,
    #[serde(default)]
    merge_request: Option<GitlabMergeRequest>,
    #[serde(default)]
    issue: Option<GitlabNotedIssue>,
}

/// The issue a note is on.
#[derive(Debug, Deserialize)]
struct GitlabNotedIssue {
    iid: u64,
    state: String,
}

#[derive(Debug, Deserialize)]
struct GitlabUser {
    id: u64,
    #[serde(default)]
    bot: bool,
}

#[derive(Debug, Deserialize)]
struct GitlabNote {
    #[serde(default)]
    note: String,
    noteable_type: String,
}

#[derive(Debug, Deserialize)]
struct GitlabMergeRequest {
    iid: u64,
    url: String,
    state: String,
    #[serde(default)]
    action: Option<String>,
    source_branch: String,
    #[serde(default)]
    last_commit: Option<GitlabCommit>,
}

#[derive(Debug, Deserialize)]
struct GitlabCommit {
    id: String,
}

#[derive(Debug, Deserialize)]
struct GitlabMergeRequestHook {
    project: GitlabProject,
    object_attributes: GitlabMergeRequest,
}

/// A design-gate command in a note on an open GitLab issue, by a person
/// (#675, #677); the sender is GitLab's user id, whose access level is
/// checked before the plan is approved or sent back.
fn gitlab_design_gate(
    e: GitlabNoteHook,
    kind: impl FnOnce(String) -> Kind,
) -> Result<Wanted, Skip> {
    let issue = e
        .issue
        .ok_or_else(|| Skip::Malformed("an issue note without its issue".into()))?;
    if issue.state != "opened" {
        return Err(ignored("the issue is not open"));
    }
    if e.user.bot {
        return Err(ignored("sent by a bot"));
    }
    let path = checked_path(&e.project.path_with_namespace, MAX_GITLAB_PARTS)?;
    Ok(Wanted {
        issue_ref: checked_ref(format!("{path}#{}", issue.iid))?,
        repo_url: e.project.web_url,
        kind: kind(e.user.id.to_string()),
    })
}

/// A delivery of GitLab event `event` (`X-Gitlab-Event`).
pub fn gitlab(event: &str, body: &[u8], label: &str) -> Result<Wanted, Skip> {
    match event {
        "Push Hook" => {
            let e: GitlabPush = parse(body)?;
            let branch = e.pushed.branch()?;
            let path = checked_path(&e.project.path_with_namespace, MAX_GITLAB_PARTS)?;
            Ok(Wanted {
                issue_ref: checked_ref(format!("{path}@{branch}"))?,
                repo_url: e.project.web_url,
                kind: Kind::Push { branch },
            })
        }
        // `/aegis fix` on the agent's MR (#254); the sender is GitLab's
        // user id, whose access level is checked before a job is made.
        "Note Hook" => {
            let e: GitlabNoteHook = parse(body)?;
            if e.object_attributes.noteable_type == "Issue" {
                let note = e.object_attributes.note.clone();
                if asks_to_approve(&note) {
                    let mode = approve_mode(&note);
                    return gitlab_design_gate(e, |sender| Kind::Approve { sender, mode });
                }
                if has_command(&note, REVISE_COMMAND) {
                    let Some(feedback) = revise_feedback(&note) else {
                        return Err(ignored(format!("`{REVISE_COMMAND}` with no feedback")));
                    };
                    return gitlab_design_gate(e, |sender| Kind::Revise { sender, feedback });
                }
            }
            if e.object_attributes.noteable_type != "MergeRequest"
                || !asks_for_fix(&e.object_attributes.note)
            {
                return Err(ignored(format!(
                    "not a comment with `{FIX_COMMAND}` on a merge request"
                )));
            }
            let mr = e
                .merge_request
                .ok_or_else(|| Skip::Malformed("a merge request note without its MR".into()))?;
            if mr.state != "opened" {
                return Err(ignored("the merge request is not open"));
            }
            if !mr.source_branch.starts_with("agent/") {
                return Err(ignored("not a merge request of the agent"));
            }
            if e.user.bot {
                return Err(ignored("sent by a bot"));
            }
            let path = checked_path(&e.project.path_with_namespace, MAX_GITLAB_PARTS)?;
            Ok(Wanted {
                issue_ref: checked_ref(format!("{path}!{}", mr.iid))?,
                repo_url: e.project.web_url,
                kind: Kind::ReviewRound {
                    pr_url: mr.url,
                    sender: e.user.id.to_string(),
                },
            })
        }
        "Issue Hook" => {
            let e: GitlabIssueHook = parse(body)?;
            if e.object_attributes.action.as_deref() == Some("close") {
                let closer = match e.user {
                    Some(u) if !u.bot => u.id.to_string(),
                    _ => return Err(ignored("not closed by a person")),
                };
                let path = checked_path(&e.project.path_with_namespace, MAX_GITLAB_PARTS)?;
                return Ok(Wanted {
                    issue_ref: checked_ref(format!("{path}#{}", e.object_attributes.iid))?,
                    repo_url: e.project.web_url,
                    kind: Kind::IssueClosed { closer },
                });
            }
            let upgrades: Vec<&str> = e
                .changes
                .labels
                .as_ref()
                .map(|c| {
                    c.current
                        .iter()
                        .filter(|l| !c.previous.iter().any(|p| p.title == l.title))
                        .filter_map(|l| upgrade_recipe(&l.title, label))
                        .collect()
                })
                .unwrap_or_default();
            match upgrades.as_slice() {
                [] => {}
                [recipe] => {
                    let recipe = plain_recipe(recipe)?;
                    let sender = match &e.user {
                        Some(u) if !u.bot => u.id.to_string(),
                        _ => return Err(ignored("an upgrade label not put on by a person")),
                    };
                    let path = checked_path(&e.project.path_with_namespace, MAX_GITLAB_PARTS)?;
                    return Ok(Wanted {
                        issue_ref: checked_ref(format!("{path}#{}", e.object_attributes.iid))?,
                        repo_url: e.project.web_url,
                        kind: Kind::Upgrade {
                            recipe,
                            sender,
                            author: e.object_attributes.author_id.map(|id| id.to_string()),
                        },
                    });
                }
                _ => return Err(ignored("more than one upgrade label put on at once")),
            }
            let has = |list: &[Titled]| list.iter().any(|l| l.title == label);
            let added = e
                .changes
                .labels
                .is_some_and(|c| has(&c.current) && !has(&c.previous));
            if !added {
                return Err(ignored(format!("not the label `{label}` put on an issue")));
            }
            let path = checked_path(&e.project.path_with_namespace, MAX_GITLAB_PARTS)?;
            let author = e.object_attributes.author_id.map(|id| id.to_string());
            Ok(Wanted {
                issue_ref: checked_ref(format!("{path}#{}", e.object_attributes.iid))?,
                repo_url: e.project.web_url,
                kind: Kind::Issue { author },
            })
        }
        "Pipeline Hook" => {
            let e: GitlabPipelineHook = parse(body)?;
            let p = e.object_attributes;
            if p.status != "failed" {
                return Err(ignored("not a failed pipeline"));
            }
            if p.tag || p.source.as_deref() == Some("merge_request_event") {
                return Err(ignored("a pipeline of a tag or merge request"));
            }
            let path = checked_path(&e.project.path_with_namespace, MAX_GITLAB_PARTS)?;
            Ok(Wanted {
                issue_ref: checked_ref(format!("{path}/-/pipelines/{}", p.id))?,
                repo_url: e.project.web_url,
                kind: Kind::CiFailure { branch: p.branch },
            })
        }
        "Merge Request Hook" => {
            let e: GitlabMergeRequestHook = parse(body)?;
            let mr = e.object_attributes;
            let merged = mr.state == "merged" || mr.action.as_deref() == Some("merge");
            let closed = mr.action.as_deref() == Some("close");
            if !merged && !closed {
                return Err(ignored("not a merged or closed merge request"));
            }
            if !mr.source_branch.starts_with("agent/") {
                return Err(ignored("not a merge request of the agent"));
            }
            let path = checked_path(&e.project.path_with_namespace, MAX_GITLAB_PARTS)?;
            Ok(Wanted {
                issue_ref: checked_ref(format!("{path}!{}", mr.iid))?,
                repo_url: e.project.web_url,
                kind: if merged {
                    Kind::PrMerged {
                        pr_url: mr.url,
                        head_sha: full_sha(mr.last_commit.map(|c| c.id)),
                    }
                } else {
                    Kind::PrClosed { pr_url: mr.url }
                },
            })
        }
        other => Err(ignored(format!("event `{other}`"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_fix_note_on_the_agents_gitlab_mr_asks_for_a_round() {
        let note = |noteable: &str, body: &str, state: &str, branch: &str, bot: bool| {
            json!({
                "object_kind": "note",
                "project": { "path_with_namespace": "acme/platform/app",
                             "web_url": "https://gitlab.com/acme/platform/app" },
                "user": { "id": 42, "username": "lan", "bot": bot },
                "object_attributes": { "note": body, "noteable_type": noteable },
                "merge_request": { "iid": 4, "state": state, "source_branch": branch,
                                   "url": "https://gitlab.com/acme/platform/app/-/merge_requests/4" }
            })
            .to_string()
            .into_bytes()
        };
        let wanted = gitlab(
            "Note Hook",
            &note(
                "MergeRequest",
                "Please:\n/aegis fix",
                "opened",
                "agent/app-1",
                false,
            ),
            "aegis",
        )
        .unwrap();
        assert_eq!(wanted.issue_ref, "acme/platform/app!4");
        assert_eq!(
            wanted.kind,
            Kind::ReviewRound {
                pr_url: "https://gitlab.com/acme/platform/app/-/merge_requests/4".into(),
                sender: "42".into()
            }
        );
        for (noteable, body, state, branch, bot) in [
            ("Issue", "/aegis fix", "opened", "agent/app-1", false),
            ("MergeRequest", "looks fine", "opened", "agent/app-1", false),
            ("MergeRequest", "/aegis fix", "merged", "agent/app-1", false),
            ("MergeRequest", "/aegis fix", "opened", "feature/x", false),
            ("MergeRequest", "/aegis fix", "opened", "agent/app-1", true),
        ] {
            assert!(
                matches!(
                    gitlab(
                        "Note Hook",
                        &note(noteable, body, state, branch, bot),
                        "aegis"
                    ),
                    Err(Skip::Ignored(_))
                ),
                "{noteable} {body} {state} {branch} {bot}"
            );
        }
    }

    #[test]
    fn a_gitlab_upgrade_label_added_names_its_recipe() {
        let hook = |previous: &[&str], current: &[&str], user: serde_json::Value| {
            let titles = |l: &[&str]| l.iter().map(|t| json!({ "title": t })).collect::<Vec<_>>();
            json!({
                "object_kind": "issue",
                "project": { "path_with_namespace": "group/app",
                             "web_url": "https://gitlab.com/group/app" },
                "object_attributes": { "iid": 3, "action": "update", "author_id": 9 },
                "user": user,
                "changes": { "labels": { "previous": titles(previous), "current": titles(current) } }
            })
            .to_string()
            .into_bytes()
        };
        let person = json!({ "id": 7, "bot": false });
        let wanted = gitlab(
            "Issue Hook",
            &hook(&["bug"], &["bug", "aegis-upgrade:boot-3"], person.clone()),
            "aegis",
        )
        .unwrap();
        assert_eq!(wanted.issue_ref, "group/app#3");
        assert_eq!(
            wanted.kind,
            Kind::Upgrade {
                recipe: "boot-3".into(),
                sender: "7".into(),
                author: Some("9".into()),
            }
        );
        // Already on the issue: no new request.
        let kept = hook(
            &["aegis-upgrade:boot-3"],
            &["aegis-upgrade:boot-3", "bug"],
            person.clone(),
        );
        assert!(matches!(
            gitlab("Issue Hook", &kept, "aegis"),
            Err(Skip::Ignored(_))
        ));
        let two = hook(&[], &["aegis-upgrade:a", "aegis-upgrade:b"], person);
        assert!(matches!(
            gitlab("Issue Hook", &two, "aegis"),
            Err(Skip::Ignored(_))
        ));
        let bot = hook(
            &[],
            &["aegis-upgrade:boot-3"],
            json!({ "id": 8, "bot": true }),
        );
        assert!(matches!(
            gitlab("Issue Hook", &bot, "aegis"),
            Err(Skip::Ignored(_))
        ));
    }

    #[test]
    fn a_gitlab_label_added_asks_for_its_issue() {
        let hook = |previous: &[&str], current: &[&str]| {
            let titles = |l: &[&str]| l.iter().map(|t| json!({ "title": t })).collect::<Vec<_>>();
            json!({
                "object_kind": "issue",
                "project": { "path_with_namespace": "group/sub/app",
                             "web_url": "https://gitlab.com/group/sub/app" },
                "object_attributes": { "iid": 3, "action": "update" },
                "changes": { "labels": { "previous": titles(previous), "current": titles(current) } }
            })
            .to_string()
            .into_bytes()
        };
        let wanted = gitlab("Issue Hook", &hook(&["bug"], &["bug", "aegis"]), "aegis").unwrap();
        assert_eq!(wanted.issue_ref, "group/sub/app#3");
        assert_eq!(wanted.repo_url, "https://gitlab.com/group/sub/app");
        assert_eq!(wanted.kind, Kind::Issue { author: None });

        let mut with_author: serde_json::Value =
            serde_json::from_slice(&hook(&["bug"], &["bug", "aegis"])).unwrap();
        with_author["object_attributes"]["author_id"] = json!(123);
        let wanted = gitlab("Issue Hook", &with_author.to_string().into_bytes(), "aegis").unwrap();
        assert_eq!(
            wanted.kind,
            Kind::Issue {
                author: Some("123".into())
            }
        );
        assert!(matches!(
            gitlab("Issue Hook", &hook(&["aegis"], &["aegis", "bug"]), "aegis"),
            Err(Skip::Ignored(_))
        ));
    }

    #[test]
    fn a_failed_gitlab_pipeline_asks_for_a_ci_job() {
        let hook = |status: &str, source: &str| {
            json!({
                "object_kind": "pipeline",
                "project": { "path_with_namespace": "group/app", "web_url": "https://gitlab.com/group/app" },
                "object_attributes": { "id": 31, "ref": "main", "tag": false,
                                       "status": status, "source": source }
            })
            .to_string()
            .into_bytes()
        };
        let wanted = gitlab("Pipeline Hook", &hook("failed", "push"), "a").unwrap();
        assert_eq!(wanted.issue_ref, "group/app/-/pipelines/31");
        assert_eq!(
            wanted.kind,
            Kind::CiFailure {
                branch: "main".into()
            }
        );
        for body in [
            hook("success", "push"),
            hook("failed", "merge_request_event"),
        ] {
            assert!(matches!(
                gitlab("Pipeline Hook", &body, "a"),
                Err(Skip::Ignored(_))
            ));
        }
    }
}

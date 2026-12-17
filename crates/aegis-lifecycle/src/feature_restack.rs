//! Stacked PRs kept on the part below them (#702, ADR 0019 §5). In
//! `stacked_prs` each part's PR targets the branch of the part before it.
//! When that branch changes (a review round, a person's push) or its PR is
//! merged, the parts above still sit on its old commits: their diff shows
//! the part below again, and they may conflict with it.
//!
//! A restack moves them, bottom first: each part's own commits are rebased
//! from where it started onto the new tip below it, gated there as the
//! feature's parts are (the repo's tests, its acceptance tests among them;
//! the plan's packages allowed in), and pushed with a lease on the tip it
//! was rebased from. When the part below was merged, the first PR above
//! moves onto what that part targeted, and its own commits are those after
//! the merged head. A conflict, a failed gate or a push someone beat stops
//! the chain at that part: nothing is pushed to it, its PR says why, and
//! the parts above it are left as they are.

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use aegis_gate::{DependencyPolicy, TestMode};
use aegis_ledger::{IssueLedger, LedgerStore, Outcome};
use aegis_pr::ChangeNote;
use aegis_provider::ModelProvider;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::answer::{FinalAnswer, Status};
use crate::error::blocking;
use crate::job::{self, Worktree};
use crate::publish::{fork_forge, fork_remote};
use crate::run::{Ending, GatePolicy, JobTree, fetch_branch, gate, gate_run};
use crate::{FeaturePlan, IssueInput, LifecycleError, Platform};

/// What a restack moves, and onto what.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureRestack {
    /// The feature's plan as approved.
    pub plan: FeaturePlan,
    /// The branch the first part above goes on now: the branch of the part
    /// that changed, or, when that part was merged, what its PR targeted
    /// (the main branch, or the nearest PR below still open).
    pub onto: String,
    /// The part below was merged (#702): its head when it was, where the
    /// first part above starts. Its PR moves onto [`Self::onto`].
    #[serde(default)]
    pub merged_head: Option<String>,
    /// The parts above, bottom first.
    pub parts: Vec<StackedPart>,
}

/// One part of a stack: its sub-job, its branch and its PR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackedPart {
    pub sub_job: String,
    /// `agent/<id>` on the fork.
    pub branch: String,
    pub pr_url: Option<String>,
}

impl FeatureRestack {
    /// One part's gate: the packages the plan proposed, the repo's tests.
    fn policy(&self) -> GatePolicy {
        GatePolicy {
            dependencies: DependencyPolicy::AllowProposed(
                self.plan
                    .dependencies
                    .iter()
                    .map(|d| aegis_gate::ProposedDependency {
                        package: d.package.clone(),
                        version: d.version.clone(),
                    })
                    .collect(),
            ),
            tests: TestMode::Reproduce,
        }
    }

    /// The answer a part's gate checks against: its own entry of the plan.
    fn answer(&self, sub_job: &str) -> FinalAnswer {
        let planned = self.plan.sub_jobs.iter().find(|s| s.id == sub_job);
        FinalAnswer {
            status: Status::Fixed,
            cause: self.plan.summary.clone(),
            evidence: vec![],
            changes: planned
                .map(|s| ChangeNote {
                    location: s.scope.join(", "),
                    note: s.title.clone(),
                })
                .into_iter()
                .collect(),
            repro: None,
            allowed_test_changes: vec![],
            allowed_reference_changes: vec![],
            stop_reason: None,
            review_replies: vec![],
            suspicious_input: vec![],
        }
    }
}

/// Where a part stopped, and why: the parts above it are left too.
struct Stopped {
    part: StackedPart,
    below: String,
    why: String,
}

/// Moves the parts of `restack` onto the branch below them, one at a time.
/// It ends [`Outcome::Integrated`] once every part is on its new base, or
/// stops at the first part that could not be moved, saying why on its PR.
pub(crate) async fn restack<P, S>(
    platform: &Platform<P, S>,
    ledger: &mut IssueLedger<'_, S>,
    issue: &IssueInput,
    restack: &FeatureRestack,
    cancel: &CancellationToken,
) -> Result<Ending, LifecycleError>
where
    P: ModelProvider + Send + Sync + 'static,
    S: LedgerStore + Send + Sync + 'static,
{
    let cfg = &platform.config;
    for part in &restack.parts {
        agent_id(&part.branch)?;
    }
    if let Some(head) = &restack.merged_head
        && !commit_id(head)
    {
        return Err(LifecycleError::Config(format!(
            "`{head}` is not the commit a merged part's head is"
        )));
    }
    let onto = &restack.onto;
    let mut below = match fetch_branch(platform, onto, &format!("{}-onto", issue.id)).await {
        Ok(tip) => tip,
        Err(e) => {
            return Ok(Ending::stop(
                Outcome::StoppedSteps,
                format!("`{onto}`, which the parts go on, cannot be read: {e}"),
            ));
        }
    };
    let mut below_branch = onto.clone();
    // Where the next part's own commits start; from the merge base when
    // nothing says.
    let mut from = restack.merged_head.clone();
    let mut moved = 0;
    for (at, part) in restack.parts.iter().enumerate() {
        if cancel.is_cancelled() {
            return Ok(Ending::stop(Outcome::StoppedSteps, "cancelled"));
        }
        let retarget = at == 0 && restack.merged_head.is_some();
        let step = Step {
            part,
            below: &below,
            below_branch: &below_branch,
            from: from.as_deref(),
            retarget,
            at,
        };
        match move_part(platform, ledger, issue, restack, step, cancel).await? {
            Moved::Rebased { old, new } => {
                moved += 1;
                from = Some(old);
                below = new;
            }
            Moved::UpToDate { tip } => {
                from = Some(tip.clone());
                below = tip;
            }
            Moved::Cancelled => return Ok(Ending::stop(Outcome::StoppedSteps, "cancelled")),
            Moved::Stopped(why) => {
                let stopped = Stopped {
                    part: part.clone(),
                    below: below_branch,
                    why,
                };
                tell(platform, &stopped).await;
                let left = restack.parts.len() - at;
                return Ok(Ending::stop(
                    Outcome::StoppedSteps,
                    format!(
                        "part `{}` could not be kept on `{}`: {}; the {} above it are left as \
                         they were",
                        stopped.part.sub_job,
                        stopped.below,
                        stopped.why,
                        left - 1
                    ),
                ));
            }
        }
        below_branch = part.branch.clone();
    }
    let pushed = if cfg.run.open_prs {
        ""
    } else {
        " (nothing pushed)"
    };
    Ok(Ending {
        outcome: Outcome::Integrated,
        reason: Some(format!(
            "{moved} of {} parts rebased onto `{onto}` and the parts below them{pushed}",
            restack.parts.len()
        )),
        pr_url: None,
        kept: None,
        patch: None,
        diagnosis: None,
        plan: None,
    })
}

/// One part to move, onto the tip below it.
struct Step<'a> {
    part: &'a StackedPart,
    below: &'a str,
    below_branch: &'a str,
    /// Where its own commits start; `None`: where it meets `below`.
    from: Option<&'a str>,
    /// Its PR moves onto `below_branch` (the part below was merged).
    retarget: bool,
    at: usize,
}

enum Moved {
    /// Rebased from `old`, its tip before, to `new`, gated and pushed.
    Rebased {
        old: String,
        new: String,
    },
    /// On `below` already: nothing to do.
    UpToDate {
        tip: String,
    },
    Stopped(String),
    /// The job was cancelled: nothing is said on the PR.
    Cancelled,
}

async fn move_part<P, S>(
    platform: &Platform<P, S>,
    ledger: &mut IssueLedger<'_, S>,
    issue: &IssueInput,
    restack: &FeatureRestack,
    step: Step<'_>,
    cancel: &CancellationToken,
) -> Result<Moved, LifecycleError>
where
    P: ModelProvider + Send + Sync + 'static,
    S: LedgerStore + Send + Sync + 'static,
{
    let cfg = &platform.config;
    let clone = &cfg.repo.path;
    let Step {
        part,
        below,
        below_branch,
        from,
        retarget,
        at,
    } = step;
    let tip = match fetch_branch(platform, &part.branch, &format!("{}-{at}", issue.id)).await {
        Ok(tip) => tip,
        Err(e) => {
            tracing::warn!(branch = %part.branch, error = %e, "reading a stacked part");
            return Ok(Moved::Stopped("its branch cannot be read".into()));
        }
    };
    if !retarget && ancestor(clone, below, &tip).await? {
        return Ok(Moved::UpToDate { tip });
    }
    // Its PR is found before anything moves: a part whose base cannot
    // follow is left as it was.
    let forge = match retarget {
        false => None,
        true => match part.pr_url.as_deref().and_then(aegis_pr::request_number) {
            None => {
                return Ok(Moved::Stopped(format!(
                    "its PR cannot be found to move it onto `{below_branch}`"
                )));
            }
            Some(number) => match fork_forge(platform) {
                Ok(forge) => Some((forge, number)),
                Err(e) => {
                    tracing::warn!(error = %e, "no forge to move a stacked PR");
                    return Ok(Moved::Stopped(format!(
                        "its PR cannot be moved onto `{below_branch}`"
                    )));
                }
            },
        },
    };
    let from = match from {
        // Its own commits start there only when it holds that commit.
        Some(from) if holds(clone, from).await? && ancestor(clone, from, &tip).await? => {
            from.to_owned()
        }
        Some(_) => {
            return Ok(Moved::Stopped(
                "it no longer starts from the head of the part below, which was rewritten".into(),
            ));
        }
        None => {
            let (repo, tip, below) = (clone.clone(), tip.clone(), below.to_owned());
            blocking("finding where the part starts", move || {
                job::merge_base(&repo, &tip, &below)
            })
            .await?
        }
    };
    let job_dir = cfg.run.state_dir.join("jobs").join(&issue.id);
    // A rebase of many commits runs off the async runtime (#876).
    let (repo, start, at_dir) = (
        clone.clone(),
        tip.clone(),
        job_dir.join(format!("restack-{at}")),
    );
    let (onto, name, email) = (
        below.to_owned(),
        cfg.identity.name.clone(),
        cfg.identity.email.clone(),
    );
    let (tree, rebased) = blocking("rebasing the part", move || {
        let tree = Worktree::create(&repo, &start, &at_dir)?;
        let rebased = rebase(tree.path(), &onto, &from, (&name, &email))?;
        let new = match rebased {
            Ok(()) => Ok(job::resolve(tree.path(), "HEAD")?),
            Err(why) => Err(why),
        };
        Ok::<_, LifecycleError>((tree, new))
    })
    .await?;
    let new = match rebased {
        Ok(new) => new,
        Err(why) => return Ok(Moved::Stopped(why)),
    };
    let profiles = cfg.repo.profiles(&platform.profiles)?;
    let started = Instant::now();
    let checked = gate(
        cfg,
        &profiles,
        JobTree {
            tree: tree.path(),
            base: below,
            job_dir: &job_dir,
        },
        &restack.answer(&part.sub_job),
        &restack.policy(),
        cancel,
    )
    .await?;
    ledger
        .gate_run(gate_run(&checked, started.elapsed()))
        .await?;
    if cancel.is_cancelled() {
        return Ok(Moved::Cancelled);
    }
    if !checked.passed() {
        let failed = checked
            .steps
            .iter()
            .find(|s| s.status == aegis_gate::StepStatus::Failed)
            .map_or("a step", |s| s.name.id());
        return Ok(Moved::Stopped(format!(
            "the gate fails once it is rebased ({failed})"
        )));
    }
    if !cfg.run.open_prs {
        return Ok(Moved::Rebased { old: tip, new });
    }
    let remote = fork_remote(platform).await?;
    let (repo, id, (pushed, expected)) = (
        clone.clone(),
        agent_id(&part.branch)?.to_owned(),
        (new.clone(), tip.clone()),
    );
    let push = tokio::task::spawn_blocking(move || {
        aegis_pr::push_rebased(&repo, &id, &pushed, &expected, &remote)
    })
    .await
    .map_err(|e| LifecycleError::Config(format!("pushing the rebased part: {e}")))?;
    if let Err(e) = push {
        tracing::warn!(branch = %part.branch, error = %e, "pushing a rebased stacked part");
        return Ok(Moved::Stopped(if lease_lost(&e) {
            "its branch moved since it was read; whoever moved it keeps it".into()
        } else {
            "its rebase could not be pushed".into()
        }));
    }
    if let Some((forge, number)) = forge
        && let Err(e) = forge.retarget_request(number, below_branch).await
    {
        // Pushed and gated: only its PR's base is behind.
        tracing::warn!(pr = number, error = %e, "moving a stacked PR onto its new base");
        return Ok(Moved::Stopped(format!(
            "it was rebased and pushed, but its PR's base could not be changed to \
             `{below_branch}`; change it by hand"
        )));
    }
    Ok(Moved::Rebased { old: tip, new })
}

/// Says on the part's PR why it was left as it was. A PR that cannot be
/// told is logged: the job's reason says it too.
async fn tell<P, S>(platform: &Platform<P, S>, stopped: &Stopped) {
    let cfg = &platform.config;
    if !cfg.run.open_prs {
        return;
    }
    let Some(number) = stopped
        .part
        .pr_url
        .as_deref()
        .and_then(aegis_pr::request_number)
    else {
        return;
    };
    let t = cfg.repo.locale.strings();
    let body = format!(
        "{}\n{}",
        aegis_pr::REPLY_MARKER,
        t.restack_stopped(
            &aegis_pr::inert(&stopped.below),
            &aegis_pr::inert(&stopped.why)
        )
    );
    let told = match fork_forge(platform) {
        Ok(forge) => forge.comment_on_request(number, &body).await,
        Err(e) => {
            tracing::warn!(error = %e, "no forge to tell a stacked PR it was left");
            return;
        }
    };
    if let Err(e) = told {
        tracing::warn!(pr = number, error = %e, "telling a stacked PR it was left");
    }
}

/// The id of an `agent/<id>` branch: a restack moves only the agent's.
fn agent_id(branch: &str) -> Result<&str, LifecycleError> {
    branch
        .strip_prefix("agent/")
        .filter(|id| !id.is_empty())
        .ok_or_else(|| LifecycleError::Config(format!("`{branch}` is not an agent branch")))
}

/// A full commit id: SHA-1 or SHA-256, lowercase hex.
fn commit_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether the clone holds commit `id`.
/// [`has_commit`], off the async runtime (#876).
async fn holds(repo: &Path, id: &str) -> Result<bool, LifecycleError> {
    let (repo, id) = (repo.to_path_buf(), id.to_owned());
    blocking("reading a commit", move || has_commit(&repo, &id)).await
}

/// [`is_ancestor`], off the async runtime (#876).
async fn ancestor(repo: &Path, ancestor: &str, of: &str) -> Result<bool, LifecycleError> {
    let (repo, ancestor, of) = (repo.to_path_buf(), ancestor.to_owned(), of.to_owned());
    blocking("comparing commits", move || {
        is_ancestor(&repo, &ancestor, &of)
    })
    .await
}

fn has_commit(repo: &Path, id: &str) -> Result<bool, LifecycleError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "cat-file",
            "-e",
            "--end-of-options",
            &format!("{id}^{{commit}}"),
        ])
        .output()
        .map_err(|e| LifecycleError::io(repo, &e))?;
    Ok(out.status.success())
}

/// Whether a push was refused because the branch moved (its lease lost),
/// rather than for another reason.
fn lease_lost(e: &aegis_pr::PrError) -> bool {
    let text = e.to_string();
    text.contains("stale info") || text.contains("[rejected]") || text.contains("fetch first")
}

fn is_ancestor(repo: &Path, ancestor: &str, of: &str) -> Result<bool, LifecycleError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            ancestor,
            of,
        ])
        .output()
        .map_err(|e| LifecycleError::io(repo, &e))?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(LifecycleError::Config(format!(
            "comparing {ancestor} with {of}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

/// Rebases the commits of `tree`'s HEAD after `from` onto `onto`, as
/// `author` commits; on a conflict the rebase is undone and `Err` says
/// where.
fn rebase(
    tree: &Path,
    onto: &str,
    from: &str,
    (name, email): (&str, &str),
) -> Result<Result<(), String>, LifecycleError> {
    let run = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(tree)
            .args(["-c", &format!("user.name={name}")])
            .args(["-c", &format!("user.email={email}")])
            // The repo's hooks are its people's, not the platform's.
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .map_err(|e| LifecycleError::io(tree, &e))
    };
    let out = run(&["rebase", "--no-autosquash", "--onto", onto, from])?;
    if out.status.success() {
        return Ok(Ok(()));
    }
    let conflicted = run(&["diff", "--name-only", "--diff-filter=U"])?;
    let files: Vec<String> = String::from_utf8_lossy(&conflicted.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    // A rebase that never started has nothing to undo.
    let _ = run(&["rebase", "--abort"])?;
    if files.is_empty() {
        tracing::warn!(
            error = %String::from_utf8_lossy(&out.stderr).trim(),
            "rebasing a stacked part"
        );
    }
    Ok(Err(if files.is_empty() {
        "it could not be rebased".to_owned()
    } else {
        format!("it conflicts in {}", files.join(", "))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merged_head_is_a_full_commit_id() {
        assert!(commit_id(&"a".repeat(40)));
        assert!(commit_id(&"0".repeat(64)));
        for bad in ["--root", "main", "abc", &"A".repeat(40), &"g".repeat(40)] {
            assert!(!commit_id(bad), "{bad}");
        }
    }

    #[test]
    fn only_an_agent_branch_is_moved() {
        assert_eq!(agent_id("agent/f7-api").unwrap(), "f7-api");
        assert!(agent_id("main").is_err());
        assert!(agent_id("agent/").is_err());
    }
}

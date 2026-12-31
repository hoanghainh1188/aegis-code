//! Step 7 of design §2: the gate passed, so the gated tree goes to
//! `agent/<issue-id>` on the fork and a PR is opened there.

use std::path::Path;

use aegis_gate::GateReport;
use aegis_lang::{CoverageFormat, RepoProfiles};
use aegis_ledger::{InputFlag, IssueLedger, LedgerStore, Tier};
use aegis_pr::{
    Bitbucket, CommitInput, Cost, Forge, GitHub, GitLab, Identity, InputFlagNote, PrContent,
    Remote, TokenSource, UntestedChanges, abandon, cobertura_files, cobertura_lines,
    cobertura_percent, jacoco_files, lcov_files, lcov_lines, lcov_percent, push_eval_base,
    push_gated, push_gated_onto, render, write_commit_message,
};
use aegis_provider::ModelProvider;

use crate::answer::FinalAnswer;
use crate::error::blocking;
use crate::review::ReviewRound;
use crate::tree_file::{MAX_REPORT_BYTES, read_found_in_tree};
use crate::{ForkConfig, ForkPlatform};
use crate::{IssueInput, LifecycleError, Platform};

/// `text` with every secret value masked before it leaves the platform
/// (#509), the masked ones counted in the ledger at `place`. Pure and
/// infallible: no text is sent unscanned.
async fn masked<S: LedgerStore + Sync>(
    ledger: &mut IssueLedger<'_, S>,
    place: &str,
    text: &str,
) -> Result<String, LifecycleError> {
    let r = aegis_gate::secrets::redact(text);
    ledger
        .secrets_blocked(place, u32::try_from(r.count()).unwrap_or(u32::MAX))
        .await?;
    Ok(r.text)
}

/// A coverage report the gate's coverage step left in `tree` (#903): the
/// sandbox wrote it, so it is read only as a file of the tree, of bounded
/// size. One that is not is no report.
fn read_report(tree: &Path, report: &Path) -> Option<String> {
    read_found_in_tree(tree, report, MAX_REPORT_BYTES)
        .inspect_err(|e| {
            tracing::warn!(report = %report.display(), error = %e, "coverage report not read");
        })
        .ok()
}

/// Line coverage from the reports the gate's coverage step left in
/// `tree`, of the parts it checked (`parts`, #199): a part it did not check
/// may hold a report of an earlier attempt. Several reports count their
/// lines together; when one gives only a rate there is no single number.
fn coverage_percent(profiles: &RepoProfiles, tree: &Path, parts: &[String]) -> Option<f64> {
    let reports: Vec<(f64, Option<(u64, u64)>)> = profiles
        .parts()
        .iter()
        .filter(|part| parts.contains(&part.dir))
        .filter_map(|part| {
            let coverage = part.profile.coverage.as_ref()?;
            let dir = tree.join(&part.dir);
            let matches = aegis_lang::find_reports(&dir, &coverage.path);
            let report = match matches.as_slice() {
                [single] => single,
                _ => return None,
            };
            let text = read_report(tree, report)?;
            match coverage.format {
                CoverageFormat::Lcov => Some((lcov_percent(&text)?, lcov_lines(&text))),
                CoverageFormat::Cobertura => {
                    Some((cobertura_percent(&text)?, cobertura_lines(&text)))
                }
                _ => None,
            }
        })
        .collect();
    if let [(percent, _)] = reports.as_slice() {
        return Some(*percent);
    }
    let lines = reports
        .iter()
        .map(|(_, lines)| *lines)
        .collect::<Option<Vec<_>>>()?;
    let (hit, found) = lines
        .iter()
        .fold((0, 0), |(h, f), (hit, found)| (h + hit, f + found));
    (found > 0).then_some(hit as f64 * 100.0 / found as f64)
}

/// An upgrade job's changed source files no test reaches (#756): the
/// lines the gated tree changes against its base, matched with the per-line
/// reports the gate's coverage step left in the parts it checked. Unknown
/// when no report is read: the coverage step did not run, or its format
/// gives no lines (Go, OpenCover).
fn untested_changes(profiles: &RepoProfiles, tree: &Path, gate: &GateReport) -> UntestedChanges {
    let checked: Vec<_> = profiles
        .parts()
        .iter()
        .filter(|part| gate.parts.contains(&part.dir))
        .collect();
    let reports: Vec<_> = checked
        .iter()
        .filter_map(|part| {
            let coverage = part.profile.coverage.as_ref()?;
            let found = aegis_lang::find_reports(&tree.join(&part.dir), &coverage.path);
            let [report] = found.as_slice() else {
                return None;
            };
            let text = read_report(tree, report)?;
            match coverage.format {
                CoverageFormat::Lcov => Some(lcov_files(&text)),
                CoverageFormat::Cobertura => Some(cobertura_files(&text)),
                CoverageFormat::Jacoco => Some(jacoco_files(&text)),
                _ => None,
            }
        })
        .collect();
    if reports.is_empty() {
        return UntestedChanges::Unknown;
    }
    let changed = match aegis_gate::changed_lines(tree, &gate.base, &gate.tree) {
        Ok(changed) => changed,
        Err(e) => {
            tracing::warn!(error = %e, "cannot list the lines the upgrade changed");
            return UntestedChanges::Unknown;
        }
    };
    // Source files of a part the gate checked; tests and build files are
    // not code a test runs.
    let sources = changed
        .into_iter()
        .filter(|(path, _)| {
            let part = profiles.part_of(path);
            let ext = Path::new(path).extension().and_then(|e| e.to_str());
            gate.parts.contains(&part.dir)
                && ext.is_some_and(|ext| {
                    part.profile
                        .profile
                        .detect
                        .extensions
                        .iter()
                        .any(|e| e.eq_ignore_ascii_case(ext))
                })
                && !aegis_gate::is_test_file(path)
        })
        .collect();
    UntestedChanges::Known(aegis_pr::untested(&sources, &reports))
}

pub(crate) struct Published {
    pub url: String,
    /// Something to tell though the PR is up to date.
    pub note: Option<String>,
}

/// The fix [`publish`] opens a PR for: the issue, the agent's answer, the
/// gate that passed it on `tree`, and the input flags the PR tells (#444).
#[derive(Clone, Copy)]
pub(crate) struct PublishContext<'a> {
    pub profiles: &'a RepoProfiles,
    pub tree: &'a Path,
    pub issue: &'a IssueInput,
    pub answer: &'a FinalAnswer,
    pub gate: &'a GateReport,
    pub flags: &'a [InputFlag],
    /// A feature's sub-job (#678): its PR targets the branch it is stacked
    /// on, and says what part of the feature it is.
    pub feature: Option<&'a crate::FeatureTask>,
    /// A feature's one PR (#678): its integration branch, `agent/<id>`,
    /// is on the fork already at this commit; nothing is pushed. Also carries
    /// any sub-jobs whose merge conflicts were resolved by the agent (#701).
    pub whole: Option<(
        &'a crate::FeatureDelivery,
        &'a str,
        &'a [crate::feature_integrate::ResolvedConflict],
    )>,
}

pub(crate) async fn publish<P, S>(
    platform: &Platform<P, S>,
    ledger: &mut IssueLedger<'_, S>,
    fix: PublishContext<'_>,
) -> Result<Published, LifecycleError>
where
    P: ModelProvider + Sync,
    S: LedgerStore + Sync,
{
    let PublishContext {
        profiles,
        tree,
        issue,
        answer,
        gate,
        flags,
        feature,
        whole,
    } = fix;
    let cfg = &platform.config;
    let light = &cfg.models.light;
    let message = write_commit_message(
        &platform.provider,
        &light.id,
        light.effort,
        &CommitInput {
            issue_title: &issue.title,
            issue_url: &issue.url,
            cause: &answer.cause,
            changes: &answer.changes,
        },
    )
    .await;
    if let Some(response) = &message.response {
        ledger
            .model_call(Tier::Light, &light.id, &response.usage)
            .await?;
    }
    let commit_message = masked(ledger, "commit message", &message.text).await?;
    // Masked before rendering too: rendering makes links inert, which
    // could hide a URL's password from the scan of the whole PR.
    let cause = masked(ledger, "PR", &answer.cause).await?;
    let mut changes = Vec::with_capacity(answer.changes.len());
    for c in &answer.changes {
        changes.push(aegis_pr::ChangeNote {
            location: masked(ledger, "PR", &c.location).await?,
            note: masked(ledger, "PR", &c.note).await?,
        });
    }
    let forge = fork_forge(platform)?;
    let remote = fork_remote(platform).await?;
    let identity = Identity {
        name: cfg.identity.name.clone(),
        email: cfg.identity.email.clone(),
    };
    let pushed = match whole {
        Some((_, tip, _)) => aegis_pr::Pushed {
            branch: aegis_pr::AgentBranch::for_issue(&issue.id)?,
            commit: tip.to_owned(),
        },
        None => {
            let (tree, id, gate) = (tree.to_path_buf(), issue.id.clone(), gate.clone());
            let (message, remote) = (commit_message.clone(), remote.clone());
            blocking("pushing the gated tree", move || {
                push_gated(&tree, &id, &gate, &message, &identity, &remote)
            })
            .await?
        }
    };
    // An eval run's PR targets a branch at the issue's old base, so it shows
    // only the agent's patch (#98).
    let target = match &issue.hidden {
        Some(_) => {
            let (tree, id, base) = (tree.to_path_buf(), issue.id.clone(), gate.base.clone());
            let remote = remote.clone();
            blocking("pushing the eval run's base", move || {
                push_eval_base(&tree, &id, &base, &remote)
            })
            .await?
            .name()
            .to_owned()
        }
        None => match feature.and_then(|f| f.stacked_on.as_ref()) {
            Some(on) => on.branch.clone(),
            None => cfg.repo.base.clone(),
        },
    };

    // The sources were checked before the gate (#508); each links to its
    // lines on the PR's commit.
    let mut evidence = Vec::with_capacity(answer.evidence.len());
    for e in &answer.evidence {
        evidence.push(aegis_pr::Evidence {
            url: crate::evidence::line_url(&cfg.repo.fork, &pushed.commit, &e.location),
            location: masked(ledger, "PR", &e.location).await?,
            excerpt: match &e.excerpt {
                Some(x) => Some(masked(ledger, "PR", x).await?),
                None => None,
            },
        });
    }
    let record = ledger.record();
    let body = render(&PrContent {
        issue_url: issue.url.clone(),
        cause,
        evidence,
        changes,
        repro_test: answer.repro.as_ref().map(|r| r.test.clone()),
        allowed_test_changes: answer.allowed_test_changes.clone(),
        allowed_reference_changes: answer.allowed_reference_changes.clone(),
        gate,
        coverage_percent: coverage_percent(profiles, tree, &gate.parts),
        untested: issue
            .upgrade
            .is_some()
            .then(|| untested_changes(profiles, tree, gate)),
        cost: Cost {
            models: record.tokens.keys().cloned().collect(),
            model_calls: record.model_calls,
            usd: record.cost_usd,
        },
        input_flags: flags
            .iter()
            .map(|f| InputFlagNote {
                source: f.source.clone(),
                location: f.location.clone(),
                excerpt: f.excerpt.clone(),
            })
            .collect(),
        locale: cfg.repo.locale,
    });
    let body = match (feature, whole) {
        (Some(task), _) => task.pr_section(&issue.url, cfg.repo.locale) + &body,
        (None, Some((delivery, _, conflicts))) => {
            delivery.pr_section(&issue.url, cfg.repo.locale, conflicts) + &body
        }
        (None, None) => body,
    };
    let body = masked(ledger, "PR", &body).await?;
    let title = commit_message.lines().next().unwrap_or("fix").to_owned();
    match forge
        .open_request(&pushed.branch, &target, &title, &body, cfg.run.draft_prs)
        .await
    {
        Ok(url) => Ok(Published { url, note: None }),
        // The feature's branch holds its merged parts: it stays.
        Err(e) if whole.is_some() => Err(e.into()),
        Err(e) => {
            // No PR, no branch: the fork is left as it was.
            let failed = e.into();
            match abandon_off_thread(tree, &pushed, remote).await {
                Ok(()) => Err(failed),
                Err(left) => Err(LifecycleError::Config(format!(
                    "{failed}; and branch `{}` could not be deleted from the fork, so it is \
                     still there: {left}",
                    pushed.branch.name()
                ))),
            }
        }
    }
}

/// Deletes the branch a PR was not opened for (#876). One left behind is
/// logged: a later run of the issue would meet it.
async fn abandon_off_thread(
    tree: &Path,
    pushed: &aegis_pr::Pushed,
    remote: aegis_pr::Remote,
) -> Result<(), LifecycleError> {
    let (tree, branch) = (tree.to_path_buf(), pushed.clone());
    let deleted = blocking("deleting the branch", move || {
        abandon(&tree, &branch, &remote)
    })
    .await;
    if let Err(e) = &deleted {
        tracing::warn!(branch = %pushed.branch.name(), error = %e, "the branch of a PR that was not opened is left on the fork");
    }
    deleted
}

/// Where a job's tokens for the fork come from, `secret` being the value
/// of its `token_env`: the secret itself, or for a service principal
/// ([`crate::EntraConfig`], #636) its access tokens, issued again before
/// each one expires (#643).
pub fn fork_token_source(fork: &ForkConfig, secret: &str) -> TokenSource {
    match &fork.entra {
        None => TokenSource::Static(secret.to_owned()),
        Some(entra) => TokenSource::Entra(std::sync::Arc::new(aegis_pr::EntraToken::new(
            &entra.authority,
            &entra.tenant,
            &entra.client_id,
            secret,
        ))),
    }
}

/// The token a job sends to the fork now from `secret`, the value of its
/// `token_env`: the secret itself, or for a service principal
/// ([`crate::EntraConfig`], #636) an access token issued for it now.
pub async fn fork_token(fork: &ForkConfig, secret: &str) -> Result<String, LifecycleError> {
    match &fork.entra {
        None => Ok(secret.to_owned()),
        Some(entra) => {
            Ok(
                aegis_pr::entra_token(&entra.authority, &entra.tenant, &entra.client_id, secret)
                    .await?,
            )
        }
    }
}

/// The fork's forge: a GitHub repository, a GitLab project (#252) or a
/// Bitbucket Cloud (#634) or Data Center (#635) or Azure Repos (#636)
/// repository, reached with
/// tokens from `source`: a GitHub repo with a fixed token or the app, an
/// Azure Repos one with a fixed token or a service principal's (#643),
/// the others only with a fixed token.
pub fn fork_forge_of(fork: &ForkConfig, source: &TokenSource) -> Result<Forge, LifecycleError> {
    Ok(match (fork.platform, source) {
        (ForkPlatform::GitHub, _) => Forge::GitHub(GitHub::with_source(
            &fork.api,
            &fork.owner,
            &fork.name,
            source.clone(),
        )?),
        (ForkPlatform::GitLab, TokenSource::Static(token)) => {
            Forge::GitLab(GitLab::new(&fork.api, &fork.path(), token)?)
        }
        (ForkPlatform::Bitbucket, TokenSource::Static(token)) => {
            Forge::Bitbucket(Bitbucket::new(&fork.api, &fork.owner, &fork.name, token)?)
        }
        (ForkPlatform::BitbucketDataCenter, TokenSource::Static(token)) => {
            Forge::BitbucketDataCenter(aegis_pr::BitbucketDataCenter::new(
                &fork.api,
                &fork.owner,
                &fork.name,
                token,
            )?)
        }
        (ForkPlatform::AzureDevOps, TokenSource::Static(_) | TokenSource::Entra(_)) => {
            Forge::AzureDevOps(aegis_pr::AzureDevOps::with_source(
                &fork.api,
                &fork.owner,
                &fork.name,
                source.clone(),
            )?)
        }
        (ForkPlatform::AzureDevOps, TokenSource::App { .. }) => {
            return Err(LifecycleError::Config(
                "the GitHub App reaches GitHub repos only".into(),
            ));
        }
        (
            ForkPlatform::GitLab | ForkPlatform::Bitbucket | ForkPlatform::BitbucketDataCenter,
            TokenSource::App { .. } | TokenSource::Entra(_),
        ) => {
            return Err(LifecycleError::Config(
                "the GitHub App reaches GitHub repos only, a service principal Azure DevOps ones"
                    .into(),
            ));
        }
    })
}

pub(crate) fn fork_forge<P, S>(platform: &Platform<P, S>) -> Result<Forge, LifecycleError> {
    fork_forge_of(&platform.config.repo.fork, &platform.github)
}

/// Where the agent's branches are: the fork, or a local bare repo. Its
/// token is asked for now, right before the push or fetch it is for: an
/// app token minted at the start of a long job would have expired.
pub(crate) async fn fork_remote<P, S>(platform: &Platform<P, S>) -> Result<Remote, LifecycleError> {
    Ok(match &platform.config.repo.fork.push_to_local {
        Some(path) => Remote::local(path)?,
        None => fork_forge(platform)?.remote_now().await?,
    })
}

/// A review round's end (#243): the tree the gate passed committed on the
/// PR's head and pushed without force, then the reply on the PR. The PR
/// stays as it is; a push refused because the branch moved fails the
/// round, with the reviewers' commits kept.
pub(crate) async fn publish_round<P, S>(
    platform: &Platform<P, S>,
    ledger: &mut IssueLedger<'_, S>,
    tree: &Path,
    issue: &IssueInput,
    round: &ReviewRound,
    answer: &FinalAnswer,
    gate: &GateReport,
) -> Result<Published, LifecycleError>
where
    P: ModelProvider + Sync,
    S: LedgerStore + Sync,
{
    let cfg = &platform.config;
    let light = &cfg.models.light;
    let message = write_commit_message(
        &platform.provider,
        &light.id,
        light.effort,
        &CommitInput {
            issue_title: &issue.title,
            issue_url: &issue.url,
            cause: &answer.cause,
            changes: &answer.changes,
        },
    )
    .await;
    if let Some(response) = &message.response {
        ledger
            .model_call(Tier::Light, &light.id, &response.usage)
            .await?;
    }
    let commit_message = masked(ledger, "commit message", &message.text).await?;
    let remote = fork_remote(platform).await?;
    let identity = Identity {
        name: cfg.identity.name.clone(),
        email: cfg.identity.email.clone(),
    };
    let pushed = push_gated_onto(
        tree,
        round.branch_id(),
        gate,
        &round.pull.head_sha,
        &commit_message,
        &identity,
        &remote,
    )
    .map_err(|e| {
        LifecycleError::Config(format!(
            "pushing to {}: {e} (someone may have pushed to it since the round began)",
            round.pull.head_ref
        ))
    })?;
    // The commit is on the PR: a reply that fails to post is told, not
    // an error.
    let reply = masked(
        ledger,
        "review reply",
        &round.reply(&pushed.commit, answer, cfg.repo.locale),
    )
    .await?;
    let note = fork_forge(platform)?
        .comment_on_request(round.pull.number, &reply)
        .await
        .err()
        .map(|e| format!("pushed, but the reply was not posted: {e}"));
    Ok(Published {
        url: round.pull.url.clone(),
        note,
    })
}

#[cfg(test)]
mod tests {
    use aegis_lang::{Language, ProfileOverrides, Profiles, ResolvedProfile};

    use super::*;

    fn profile(language: Language, coverage: &str) -> ResolvedProfile {
        let overrides: ProfileOverrides = toml::from_str(coverage).unwrap();
        Profiles::builtin()
            .unwrap()
            .get(language)
            .unwrap()
            .resolve(&overrides)
            .unwrap()
    }

    fn rust_and_python() -> RepoProfiles {
        let rust = r#"
[gate]
coverage = ["true"]
[coverage]
format = "lcov"
path = "lcov.info"
"#;
        let python = r#"
[gate]
coverage = ["true"]
[coverage]
format = "cobertura"
path = "coverage.xml"
"#;
        RepoProfiles::new(
            profile(Language::Rust, rust),
            vec![("py".into(), profile(Language::Python, python))],
        )
        .unwrap()
    }

    #[test]
    fn coverage_comes_from_the_parts_the_gate_checked() {
        let tree = std::env::temp_dir().join(format!("aegis-coverage-{}", std::process::id()));
        std::fs::create_dir_all(tree.join("py")).unwrap();
        // The root's report is left from an earlier attempt.
        std::fs::write(tree.join("lcov.info"), "LF:10\nLH:1\n").unwrap();
        std::fs::write(
            tree.join("py/coverage.xml"),
            r#"<coverage line-rate="0.9" lines-covered="27" lines-valid="30">"#,
        )
        .unwrap();
        let profiles = rust_and_python();
        let py = vec!["py".to_owned()];
        assert_eq!(coverage_percent(&profiles, &tree, &py), Some(90.0));
        // Both checked: their lines together, 28 of 40.
        let both = vec![String::new(), "py".to_owned()];
        assert_eq!(coverage_percent(&profiles, &tree, &both), Some(70.0));
        // Only rates to go by: no single number.
        std::fs::write(
            tree.join("py/coverage.xml"),
            r#"<coverage line-rate="0.9">"#,
        )
        .unwrap();
        assert_eq!(coverage_percent(&profiles, &tree, &both), None);
        assert_eq!(coverage_percent(&profiles, &tree, &py), Some(90.0));
        let _ = std::fs::remove_dir_all(&tree);
    }

    /// A report the sandbox left as a link out of the tree is no report
    /// (#903): its target is not read.
    #[test]
    fn a_coverage_report_that_is_a_link_is_not_read() {
        let root = std::env::temp_dir().join(format!("aegis-coverage-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let tree = root.join("tree");
        std::fs::create_dir_all(tree.join("py")).unwrap();
        std::fs::write(root.join("host.info"), "LF:10\nLH:9\n").unwrap();
        std::os::unix::fs::symlink(root.join("host.info"), tree.join("lcov.info")).unwrap();
        let profiles = rust_and_python();
        assert_eq!(coverage_percent(&profiles, &tree, &[String::new()]), None);
        assert_eq!(
            read_report(&tree, &root.join("host.info")),
            None,
            "a path outside the tree is not read"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn gate_of(base: String, tree: String) -> GateReport {
        GateReport {
            steps: vec![],
            tree,
            base,
            references: Default::default(),
            parts: vec![String::new()],
            scope_warnings: vec![],
            secrets_found: 0,
            sidecars: None,
        }
    }

    const SECURITY: &str = "src/main/java/org/x/petclinic/security/BasicAuthenticationConfig.java";
    const VISIT: &str = "src/main/java/org/x/petclinic/model/Visit.java";

    /// The `rest-01` case (#735, #756): petclinic-rest's tests run with
    /// security off, so the upgraded `SecurityFilterChain` runs in no test.
    #[test]
    fn an_upgrade_lists_the_security_configuration_no_test_runs() {
        let tree = std::env::temp_dir().join(format!("aegis-untested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tree);
        for dir in [
            "src/main/java/org/x/petclinic/security",
            "src/main/java/org/x/petclinic/model",
            "src/test/java/org/x/petclinic",
            "target/site/jacoco",
        ] {
            std::fs::create_dir_all(tree.join(dir)).unwrap();
        }
        let write = |path: &str, text: &str| std::fs::write(tree.join(path), text).unwrap();
        write(".gitignore", "target/\n");
        write("pom.xml", "<project>2.7</project>\n");
        write(
            SECURITY,
            "package org.x;\nclass A {\n  void chain() {\n    old();\n  }\n}\n",
        );
        write(
            VISIT,
            "package org.x;\nclass V {\n  void at() {\n    old();\n  }\n}\n",
        );
        write(
            "src/test/java/org/x/petclinic/VisitTests.java",
            "class T {}\n",
        );
        git(&tree, &["init", "-q"]);
        git(&tree, &["add", "-A"]);
        git(&tree, &["commit", "-qm", "base"]);
        let base = git(&tree, &["rev-parse", "HEAD"]);
        // The upgrade: the pom, the chain's line, Visit's line, a test.
        write("pom.xml", "<project>3.0</project>\n");
        write(
            SECURITY,
            "package org.x;\nclass A {\n  void chain() {\n    http.authorizeHttpRequests();\n  }\n}\n",
        );
        write(
            VISIT,
            "package org.x;\nclass V {\n  void at() {\n    now();\n  }\n}\n",
        );
        write(
            "src/test/java/org/x/petclinic/VisitTests.java",
            "class T { int x; }\n",
        );
        git(&tree, &["add", "-A"]);
        let gated = git(&tree, &["write-tree"]);
        // The Java profile's own coverage step and JaCoCo report.
        let profiles = RepoProfiles::new(profile(Language::Java, ""), vec![]).unwrap();
        let gate = gate_of(base, gated);
        // No report yet: the platform cannot tell.
        assert_eq!(
            untested_changes(&profiles, &tree, &gate),
            UntestedChanges::Unknown
        );

        write(
            "target/site/jacoco/jacoco.xml",
            r#"<?xml version="1.0"?><!DOCTYPE report><report name="petclinic">
            <package name="org/x/petclinic/security"><sourcefile name="BasicAuthenticationConfig.java">
              <line nr="3" mi="2" ci="0"/><line nr="4" mi="5" ci="0"/></sourcefile></package>
            <package name="org/x/petclinic/model"><sourcefile name="Visit.java">
              <line nr="3" mi="0" ci="2"/><line nr="4" mi="0" ci="3"/></sourcefile></package>
            </report>"#,
        );
        assert_eq!(
            untested_changes(&profiles, &tree, &gate),
            UntestedChanges::Known(vec![aegis_pr::Untested {
                path: SECURITY.into(),
                reach: aegis_pr::Reach::LinesNotRun(vec![4]),
            }])
        );
        let _ = std::fs::remove_dir_all(&tree);
    }
}

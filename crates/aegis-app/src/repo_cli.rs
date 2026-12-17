//! Registered repos from the server's command line (#234), audited as
//! `cli`:
//!
//! ```text
//! aegis-server --config <file> repo <command>
//!   add <repo-file>      # registers it and clones it
//!   update <repo-file>   # replaces all but its slug; fetches its clone
//!   show <slug>          # prints it as a repo file (JSON)
//!   list                 # a paused repo ends with `paused`
//!   pause <slug> [--reason <text>] [--cancel-queued]
//!   resume <slug>        # its queued jobs run again (#374)
//! ```
//!
//! A repo file is TOML, or JSON when its name ends in `.json`:
//!
//! ```toml
//! slug = "typst"                      # in paths and branch names
//! url = "https://github.com/typst/typst"
//! default_branch = "main"             # the default
//! language = "rust"
//! mode = "poc"                        # a `[modes.<name>]` of the server; poc by default
//! max_concurrent_jobs = 1             # the default
//!
//! [settings]                          # aegis_lifecycle::RepoSettings
//! fork = { owner = "aegis-bot", name = "typst", token_env = "AEGIS_GITHUB_TOKEN" }
//! ```
//!
//! A repo is checked against its mode's configuration (`[modes]`) before
//! anything is written, as a worker will read it. Its clone is made at
//! `<state_dir>/repos/<slug>` of that mode, with the fork's token when
//! the secret store has it (a private repo); workers fetch its main branch
//! before each job.

use std::path::Path;

use aegis_lang::Language;
use aegis_lifecycle::{Modes, RepoSettings, RepoSpec};
use aegis_secrets::Secrets;
use aegis_store::{Actor, ModeName, Page, Repo, Store};
use serde::{Deserialize, Serialize};

pub const USAGE: &str = "\
aegis-server --config <file> repo <command>, the command one of:
  add <repo-file>
  update <repo-file>
  show <slug>
  list
  pause <slug> [--reason <text>] [--cancel-queued]
  resume <slug>";

/// Whether `first`, the first argument, is this module's command.
pub fn is_command(first: &str) -> bool {
    first == "repo"
}

/// What a repo file holds; `repo show` prints the same.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoFile {
    pub slug: String,
    pub url: String,
    #[serde(default = "main_branch")]
    pub default_branch: String,
    pub language: Language,
    #[serde(default = "poc")]
    pub mode: String,
    #[serde(default = "one")]
    pub max_concurrent_jobs: u32,
    /// The tenant (contract) it is registered in (#525), by slug; the
    /// default tenant when absent. Read by `add` only: a repo keeps its
    /// tenant on `update`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    pub settings: RepoSettings,
}

fn main_branch() -> String {
    "main".into()
}

fn poc() -> String {
    ModeName::POC.as_str().into()
}

fn one() -> u32 {
    1
}

impl RepoFile {
    /// Read from `path`: JSON when it ends in `.json`, TOML otherwise.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let json = path.extension().is_some_and(|e| e == "json");
        let file: Self = if json {
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?
        } else {
            toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?
        };
        Ok(file)
    }

    pub fn spec(&self) -> Result<RepoSpec, String> {
        let mode = ModeName::parse(&self.mode).map_err(|e| e.to_string())?;
        Ok(RepoSpec {
            slug: self.slug.clone(),
            url: self.url.clone(),
            default_branch: self.default_branch.clone(),
            language: self.language,
            mode,
            max_concurrent_jobs: self.max_concurrent_jobs,
            settings: self.settings.clone(),
            tenant: None,
        })
    }

    /// [`Self::spec`] with its tenant read from `store` (#525).
    pub async fn spec_in(&self, store: &Store) -> Result<RepoSpec, String> {
        let tenant = match &self.tenant {
            None => None,
            Some(slug) => Some(
                store
                    .tenant_by_slug(slug)
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("no tenant `{slug}`; add it with `tenant add`"))?,
            ),
        };
        Ok(RepoSpec {
            tenant,
            ..self.spec()?
        })
    }

    /// `repo` as a file `update` takes back.
    pub fn of(repo: &Repo) -> Result<Self, String> {
        let bad = |e: String| format!("repo `{}`: {e}", repo.slug);
        Ok(Self {
            slug: repo.slug.clone(),
            url: repo.url.clone(),
            default_branch: repo.default_branch.clone(),
            language: serde_json::from_value(serde_json::Value::String(repo.language.clone()))
                .map_err(|e| bad(e.to_string()))?,
            mode: repo.mode.as_str().into(),
            max_concurrent_jobs: repo.max_concurrent_jobs,
            tenant: None,
            settings: serde_json::from_value(repo.config.clone())
                .map_err(|e| bad(e.to_string()))?,
        })
    }
}

/// The token for cloning a private repo: the fork's, when the store has
/// it, or the app's (ADR 0017).
async fn read_token(
    secrets: &Secrets,
    app: Option<&crate::github_app::AppHandle>,
    spec: &RepoSpec,
    tenant: aegis_store::TenantId,
) -> Result<Option<String>, String> {
    crate::github_app::read_token(secrets, app, &spec.settings, &spec.url, tenant).await
}

/// The secret `name`, a fork's `token_env`, when the store has it; the
/// pages clone with it too (#330).
pub async fn fork_token(secrets: &Secrets, name: &str) -> Result<Option<String>, String> {
    Ok(secrets
        .get_or_load(name)
        .await
        .map_err(|e| format!("{name}: {e}"))?
        .map(|t| t.expose().to_owned()))
}

async fn by_slug(store: &Store, slug: &str) -> Result<Repo, String> {
    store
        .repo_by_slug(slug)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no repo `{slug}`"))
}

/// `pause`'s options: `--reason <text>` and `--cancel-queued`.
fn pause_options<'a>(args: &[&'a str]) -> Result<(Option<&'a str>, bool), String> {
    let (mut reason, mut cancel) = (None, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "--reason" => reason = Some(*rest.next().ok_or(USAGE)?),
            "--cancel-queued" => cancel = true,
            _ => return Err(USAGE.into()),
        }
    }
    Ok((reason, cancel))
}

/// Runs one command (`args` after `repo`); what to print.
pub async fn run(
    store: &Store,
    modes: &Modes,
    secrets: &Secrets,
    app: Option<&crate::github_app::AppHandle>,
    args: &[String],
) -> Result<String, String> {
    let actor = Actor::cli();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [verb @ ("add" | "update"), file] => {
            let spec = RepoFile::load(Path::new(file))?.spec_in(store).await?;
            // An update keeps the repo's tenant unless the file names one.
            let tenant = match &spec.tenant {
                Some(t) => t.id,
                None => store
                    .repo_by_slug(&spec.slug)
                    .await
                    .map_err(|e| e.to_string())?
                    .map_or(aegis_store::TenantId::DEFAULT, |r| r.tenant_id),
            };
            crate::github_app::check_binding(store, &spec.settings, &spec.url, tenant).await?;
            let token = read_token(secrets, app, &spec, tenant).await?;
            let token = token.as_deref();
            let repo = if *verb == "add" {
                modes.add(store, &spec, token, &actor).await
            } else {
                modes.update(store, &spec, token, &actor).await
            }
            .map_err(|e| e.to_string())?;
            let clone = modes
                .run_config(&repo)
                .map_err(|e| e.to_string())?
                .repo
                .path;
            let done = if *verb == "add" { "added" } else { "updated" };
            Ok(format!(
                "repo `{}` {done} (id {}), cloned at {}\n\
                 give people roles with `grant <email> {} maintainer|reviewer|viewer`",
                repo.slug,
                repo.id.0,
                clone.display(),
                repo.slug
            ))
        }
        ["show", slug] => {
            let repo = by_slug(store, slug).await?;
            serde_json::to_string_pretty(&RepoFile::of(&repo)?).map_err(|e| e.to_string())
        }
        ["pause", slug, rest @ ..] => {
            let (reason, cancel_queued) = pause_options(rest)?;
            let repo = by_slug(store, slug).await?;
            let paused = store
                .pause_repo_by(repo.id, reason, cancel_queued, &actor)
                .await
                .map_err(|e| e.to_string())?;
            Ok(format!(
                "repo `{slug}` paused; {} queued job(s) cancelled, the others wait \
                 until `repo resume {slug}`",
                paused.cancelled
            ))
        }
        ["resume", slug] => {
            let repo = by_slug(store, slug).await?;
            store
                .resume_repo_by(repo.id, &actor)
                .await
                .map_err(|e| e.to_string())?;
            Ok(format!("repo `{slug}` resumed; its queued jobs run again"))
        }
        ["list"] => {
            let paused: Vec<_> = store
                .paused_repos()
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|p| p.repo_id)
                .collect();
            let mut lines = Vec::new();
            let mut page = Some(Page::first(Page::MAX_LIMIT));
            while let Some(p) = page {
                let found = store.list_repos(p).await.map_err(|e| e.to_string())?;
                lines.extend(found.items.iter().map(|r| {
                    let state = if paused.contains(&r.id) {
                        "\tpaused"
                    } else {
                        ""
                    };
                    format!(
                        "{}\t{}\t{}\t{}\t{}{state}",
                        r.slug,
                        r.mode.as_str(),
                        r.language,
                        r.default_branch,
                        r.url
                    )
                }));
                page = found.next_page();
            }
            if lines.is_empty() {
                Ok("no repos".into())
            } else {
                Ok(lines.join("\n"))
            }
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
slug = "typst"
url = "https://github.com/typst/typst"
language = "rust"

[settings]
fork = { owner = "aegis-bot", name = "typst", token_env = "AEGIS_GITHUB_TOKEN" }
"#;

    #[test]
    fn a_repo_file_has_defaults_and_refuses_unknown_keys() {
        let file: RepoFile = toml::from_str(FILE).unwrap();
        let spec = file.spec().unwrap();
        assert_eq!(spec.default_branch, "main");
        assert_eq!(spec.mode, ModeName::POC);
        assert_eq!(spec.max_concurrent_jobs, 1);
        assert_eq!(spec.language, Language::Rust);

        let typo = FILE.replace("language", "lang = \"rust\"\nlanguage");
        assert!(toml::from_str::<RepoFile>(&typo).is_err());
        let in_settings = FILE.replace("[settings]", "[settings]\nimag = \"x\"");
        assert!(toml::from_str::<RepoFile>(&in_settings).is_err());
        // Any name the store takes (#591); whether the server has its
        // configuration is checked when the repo is registered.
        let eu = RepoFile {
            mode: "customer-eu".into(),
            ..file.clone()
        };
        assert_eq!(eu.spec().unwrap().mode.as_str(), "customer-eu");
        let bad = RepoFile {
            mode: "Customer EU".into(),
            ..file
        };
        assert!(bad.spec().unwrap_err().contains("mode"));
    }

    /// The `[settings.apm]` examples of the AMS runbook (#899).
    fn runbook_apm_examples() -> Vec<&'static str> {
        const RUNBOOK: &str = include_str!("../../../docs/runbook/ams-integrations.md");
        RUNBOOK
            .split("```toml\n")
            .skip(1)
            .filter_map(|block| block.split("```").next())
            .filter(|block| block.starts_with("[settings.apm]"))
            .collect()
    }

    #[test]
    fn the_runbooks_apm_examples_are_repo_files() {
        let examples = runbook_apm_examples();
        assert_eq!(examples.len(), 2, "Sentry and Datadog");
        for example in examples {
            let text =
                format!("{FILE}\n{example}\n[settings.apm_anomaly]\nreport_to = \"github\"\n");
            let file: RepoFile = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
            assert!(file.settings.apm.is_some(), "{example}");
            let stored = serde_json::to_value(&file.settings).unwrap();
            assert_eq!(stored["apm_anomaly"]["report_to"], "github");
            let back: RepoSettings = serde_json::from_value(stored).unwrap();
            assert_eq!(back, file.settings);
        }
    }

    #[test]
    fn what_show_prints_is_a_file_update_takes() {
        let file: RepoFile = toml::from_str(FILE).unwrap();
        let repo = Repo {
            id: aegis_store::RepoId(3),
            slug: file.slug.clone(),
            url: file.url.clone(),
            default_branch: "main".into(),
            language: "rust".into(),
            mode: ModeName::POC,
            max_concurrent_jobs: 1,
            config: serde_json::to_value(&file.settings).unwrap(),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            tenant_id: aegis_store::TenantId::DEFAULT,
        };
        let shown = serde_json::to_string_pretty(&RepoFile::of(&repo).unwrap()).unwrap();
        let back: RepoFile = serde_json::from_str(&shown).unwrap();
        assert_eq!(back, file);
    }
}

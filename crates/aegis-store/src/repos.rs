use crate::audit::{self, Target};
use crate::tx;
use crate::types::{ModeName, count};
use crate::{Actor, NewRepo, Page, PageOf, Repo, RepoId, Store, StoreError};

const MAX_SLUG_LEN: usize = 128;

/// Same rule as the `repos.slug` CHECK, to say what is wrong before the
/// database does: the slug ends up in paths and branch names.
fn check_slug(slug: &str) -> Result<(), StoreError> {
    let ok = slug.len() <= MAX_SLUG_LEN
        && slug
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(StoreError::Invalid {
            field: "slug",
            message: format!(
                "`{slug}`: ASCII letters, digits, `.`, `_`, `-`, starting with a letter or digit, at most {MAX_SLUG_LEN} bytes"
            ),
        })
    }
}

/// Lower case, without a trailing `/` or `.git`: the same as the SQL of
/// [`Store::repo_by_remote`] does to the stored URLs.
fn normalized_remote(remote: &str) -> String {
    let lower = remote.trim().to_ascii_lowercase();
    let bare = lower.trim_end_matches('/');
    bare.strip_suffix(".git").unwrap_or(bare).to_owned()
}

fn max_jobs(n: u32) -> Result<i32, StoreError> {
    i32::try_from(n)
        .ok()
        .filter(|n| *n >= 1)
        .ok_or_else(|| StoreError::Invalid {
            field: "max_concurrent_jobs",
            message: format!("{n}: from 1 to {}", i32::MAX),
        })
}

/// The repo's settings as they are after `action`, in the audit log.
async fn audit_repo(
    tx: &mut sqlx::PgConnection,
    actor: &Actor,
    action: &str,
    repo: &Repo,
) -> Result<(), StoreError> {
    let detail = serde_json::json!({
        "slug": repo.slug,
        "url": repo.url,
        "default_branch": repo.default_branch,
        "language": repo.language,
        "mode": repo.mode.as_str(),
        "max_concurrent_jobs": repo.max_concurrent_jobs,
        "tenant": repo.tenant_id.0,
        "config": repo.config,
    });
    let target = Target {
        repo: Some(repo.id),
        job: None,
    };
    audit::record(tx, actor, action, target, detail).await
}

/// Whether `config` puts the repo in shadow mode (#699), as the
/// `jobs_take_repo_shadow` trigger reads it.
fn shadow_of(config: &serde_json::Value) -> bool {
    config
        .get("shadow")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// Shadow mode turned on or off (#699), audited apart from the rest of the
/// settings: it says whether the repo's next jobs may write to the forge
/// and the tracker.
async fn audit_shadow(
    tx: &mut sqlx::PgConnection,
    actor: &Actor,
    before: bool,
    repo: &Repo,
) -> Result<(), StoreError> {
    let now = shadow_of(&repo.config);
    if now == before {
        return Ok(());
    }
    let action = if now {
        "repo.shadow_on"
    } else {
        "repo.shadow_off"
    };
    let target = Target {
        repo: Some(repo.id),
        job: None,
    };
    audit::record(
        tx,
        actor,
        action,
        target,
        serde_json::json!({ "slug": repo.slug }),
    )
    .await
}

struct RepoRow {
    id: i64,
    slug: String,
    url: String,
    default_branch: String,
    language: String,
    mode: String,
    max_concurrent_jobs: i32,
    config: serde_json::Value,
    created_at: time::OffsetDateTime,
    tenant_id: i64,
}

impl TryFrom<RepoRow> for Repo {
    type Error = StoreError;

    fn try_from(row: RepoRow) -> Result<Self, StoreError> {
        Ok(Self {
            id: RepoId(row.id),
            slug: row.slug,
            url: row.url,
            default_branch: row.default_branch,
            language: row.language,
            mode: ModeName::decode("repos.mode", &row.mode)?,
            max_concurrent_jobs: count("repos.max_concurrent_jobs", row.max_concurrent_jobs)?,
            config: row.config,
            created_at: row.created_at,
            tenant_id: crate::TenantId(row.tenant_id),
        })
    }
}

impl Store {
    pub async fn create_repo(&self, repo: &NewRepo) -> Result<Repo, StoreError> {
        self.create_repo_by(repo, &Actor::system()).await
    }

    /// [`Store::create_repo`], audited as done by `actor` with the
    /// settings it registered.
    pub async fn create_repo_by(&self, repo: &NewRepo, actor: &Actor) -> Result<Repo, StoreError> {
        self.create_repo_in_by(repo, crate::TenantId::DEFAULT, actor)
            .await
    }

    /// [`Store::create_repo_by`] in `tenant` (#525).
    pub async fn create_repo_in_by(
        &self,
        repo: &NewRepo,
        tenant: crate::TenantId,
        actor: &Actor,
    ) -> Result<Repo, StoreError> {
        check_slug(&repo.slug)?;
        let max_jobs = max_jobs(repo.max_concurrent_jobs)?;
        let mut tx = self.begin().await?;
        let work = async {
            let created: Repo = sqlx::query_as!(
                RepoRow,
                "INSERT INTO repos (slug, url, default_branch, language, mode, max_concurrent_jobs, config, tenant_id)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 RETURNING id, slug, url, default_branch, language, mode, max_concurrent_jobs, config, created_at, tenant_id",
                repo.slug,
                repo.url,
                repo.default_branch,
                repo.language,
                repo.mode.as_str(),
                max_jobs,
                repo.config,
                tenant.0,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(StoreError::from_db)?
            .try_into()?;
            audit_repo(&mut tx, actor, "repo.register", &created).await?;
            audit_shadow(&mut tx, actor, false, &created).await?;
            Ok::<_, StoreError>(created)
        }
        .await;
        tx::commit(tx, work).await
    }

    /// Replaces everything but the slug of the repo `repo.slug` names,
    /// audited as done by `actor` with the settings it now has (#234).
    /// `NotFound` when there is no such repo.
    pub async fn update_repo_by(&self, repo: &NewRepo, actor: &Actor) -> Result<Repo, StoreError> {
        let max_jobs = max_jobs(repo.max_concurrent_jobs)?;
        let mut tx = self.begin().await?;
        let work = async {
            let before = sqlx::query_scalar!(
                "SELECT config FROM repos WHERE slug = $1 FOR UPDATE",
                repo.slug,
            )
            .fetch_optional(&mut *tx)
            .await?
            .is_some_and(|config| shadow_of(&config));
            let updated: Repo = sqlx::query_as!(
                RepoRow,
                "UPDATE repos
                 SET url = $2, default_branch = $3, language = $4, mode = $5,
                     max_concurrent_jobs = $6, config = $7
                 WHERE slug = $1
                 RETURNING id, slug, url, default_branch, language, mode, max_concurrent_jobs, config, created_at, tenant_id",
                repo.slug,
                repo.url,
                repo.default_branch,
                repo.language,
                repo.mode.as_str(),
                max_jobs,
                repo.config,
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(StoreError::from_db)?
            .ok_or_else(|| StoreError::NotFound(format!("repo `{}`", repo.slug)))?
            .try_into()?;
            audit_repo(&mut tx, actor, "repo.update", &updated).await?;
            audit_shadow(&mut tx, actor, before, &updated).await?;
            Ok::<_, StoreError>(updated)
        }
        .await;
        tx::commit(tx, work).await
    }

    pub async fn repo(&self, id: RepoId) -> Result<Option<Repo>, StoreError> {
        sqlx::query_as!(
            RepoRow,
            "SELECT id, slug, url, default_branch, language, mode, max_concurrent_jobs, config, created_at, tenant_id
             FROM repos WHERE id = $1",
            id.0,
        )
        .fetch_optional(&mut *self.db().await?)
        .await?
        .map(Repo::try_from)
        .transpose()
    }

    pub async fn repo_by_slug(&self, slug: &str) -> Result<Option<Repo>, StoreError> {
        sqlx::query_as!(
            RepoRow,
            "SELECT id, slug, url, default_branch, language, mode, max_concurrent_jobs, config, created_at, tenant_id
             FROM repos WHERE slug = $1",
            slug,
        )
        .fetch_optional(&mut *self.db().await?)
        .await?
        .map(Repo::try_from)
        .transpose()
    }

    /// The repo registered for `remote`: its URL (`https://github.com/typst/typst`,
    /// with or without `.git` or a trailing `/`) or its path `owner/name`
    /// (`group/sub/project` on GitLab), matched against the end of the
    /// URLs. Case does not matter. `Conflict` when more than one repo
    /// matches: which one is meant is not for this to guess.
    pub async fn repo_by_remote(&self, remote: &str) -> Result<Option<Repo>, StoreError> {
        let remote = normalized_remote(remote);
        let (url, path) = if remote.contains("://") {
            (Some(remote.as_str()), None)
        } else {
            (None, Some(remote.trim_start_matches('/')))
        };
        // A bare name would match any owner's repo of that name.
        if url.is_none() && !path.is_some_and(|p| p.contains('/')) {
            return Ok(None);
        }
        let rows = sqlx::query_as!(
            RepoRow,
            r"SELECT id, slug, url, default_branch, language, mode, max_concurrent_jobs, config, created_at, tenant_id
              FROM repos
              WHERE lower(regexp_replace(url, '(\.git)?/*$', '')) = $1
                 OR right(lower(regexp_replace(url, '(\.git)?/*$', '')), length($2) + 1) = '/' || $2
              ORDER BY id LIMIT 2",
            url,
            path,
        )
        .fetch_all(&mut *self.db().await?)
        .await?;
        match <[RepoRow; 2]>::try_from(rows) {
            Ok([a, b]) => Err(StoreError::Conflict(format!(
                "`{remote}` matches repos {} and {}",
                a.slug, b.slug
            ))),
            Err(rows) => rows.into_iter().next().map(Repo::try_from).transpose(),
        }
    }

    /// Oldest first.
    pub async fn list_repos(&self, page: Page) -> Result<PageOf<Repo>, StoreError> {
        let rows = sqlx::query_as!(
            RepoRow,
            "SELECT id, slug, url, default_branch, language, mode, max_concurrent_jobs, config, created_at, tenant_id
             FROM repos WHERE $1::bigint IS NULL OR id > $1
             ORDER BY id LIMIT $2",
            page.cursor(),
            page.fetch(),
        )
        .fetch_all(&mut *self.db().await?)
        .await?;
        let repos = rows
            .into_iter()
            .map(Repo::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(PageOf::new(repos, page, |r| r.id.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_are_compared_without_case_slash_or_git() {
        for remote in [
            "https://GitHub.com/typst/typst",
            "https://github.com/typst/typst/",
            " https://github.com/typst/typst.git/ ",
        ] {
            assert_eq!(normalized_remote(remote), "https://github.com/typst/typst");
        }
        assert_eq!(normalized_remote("Typst/Typst"), "typst/typst");
    }
}

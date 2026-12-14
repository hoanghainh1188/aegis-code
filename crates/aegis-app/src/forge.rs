//! The forges as the API, the webhooks and the pages all name them
//! (#831): the environment variables of their API roots, tokens and
//! webhook secrets, and how a repo URL names its project.

/// The GitHub API root, `https://api.github.com` when unset.
pub const GITHUB_API_ENV: &str = "AEGIS_GITHUB_API";
/// The secret: a token that may comment on the issues of the registered
/// repos; no comments while the store has none.
pub const COMMENT_TOKEN_ENV: &str = "AEGIS_GITHUB_COMMENT_TOKEN";

/// The GitLab API root, `https://gitlab.com/api/v4` when unset; a
/// self-hosted instance's otherwise.
pub const GITLAB_API_ENV: &str = "AEGIS_GITLAB_API";
/// The secret: a token that may comment on the issues of the registered
/// GitLab projects; no comments while the store has none.
pub const GITLAB_COMMENT_TOKEN_ENV: &str = "AEGIS_GITLAB_COMMENT_TOKEN";

/// The Bitbucket Cloud API root, [`aegis_pr::BITBUCKET_API`] when unset
/// (#634).
pub const BITBUCKET_API_ENV: &str = "AEGIS_BITBUCKET_API";
/// The secret: a token of the registered Bitbucket repositories that may
/// read who may write to them (repository admin scope) and comment on
/// their pull requests.
pub const BITBUCKET_COMMENT_TOKEN_ENV: &str = "AEGIS_BITBUCKET_COMMENT_TOKEN";

/// The Bitbucket Data Center API root (`https://<host>/rest/api/1.0`,
/// #635); no Data Center webhook queues a round while it is unset.
pub const BITBUCKET_DC_API_ENV: &str = "AEGIS_BITBUCKET_DC_API";
/// The secret: an HTTP access token of the instance that may read who may
/// write to the registered repositories and comment on their pull
/// requests.
pub const BITBUCKET_DC_COMMENT_TOKEN_ENV: &str = "AEGIS_BITBUCKET_DC_COMMENT_TOKEN";

/// The Azure DevOps organization or collection URL
/// (`https://dev.azure.com/<org>`, #636); no Azure DevOps service hook
/// queues a round while it is unset.
pub const AZURE_DEVOPS_URL_ENV: &str = "AEGIS_AZURE_DEVOPS_URL";
/// The secret: a personal access token of the organization that may read
/// its identities and comment on the registered repositories' pull
/// requests; with [`AZURE_DEVOPS_TENANT_ENV`] and
/// [`AZURE_DEVOPS_CLIENT_ID_ENV`], the client secret of a Microsoft Entra
/// service principal that may (#643).
pub const AZURE_DEVOPS_COMMENT_TOKEN_ENV: &str = "AEGIS_AZURE_DEVOPS_COMMENT_TOKEN";
/// The service principal's tenant (ID or domain), with
/// [`AZURE_DEVOPS_CLIENT_ID_ENV`] (#643).
pub const AZURE_DEVOPS_TENANT_ENV: &str = "AEGIS_AZURE_DEVOPS_TENANT";
/// The service principal's application (client) ID (#643).
pub const AZURE_DEVOPS_CLIENT_ID_ENV: &str = "AEGIS_AZURE_DEVOPS_CLIENT_ID";
/// Where the service principal's tokens are issued;
/// [`aegis_pr::ENTRA_AUTHORITY`] when unset (#643).
pub const AZURE_DEVOPS_AUTHORITY_ENV: &str = "AEGIS_AZURE_DEVOPS_AUTHORITY";

pub const DEFAULT_GITHUB_API: &str = "https://api.github.com";
pub const DEFAULT_GITLAB_API: &str = "https://gitlab.com/api/v4";

pub const GITHUB_SECRET_ENV: &str = "AEGIS_GITHUB_WEBHOOK_SECRET";
pub const GITLAB_TOKEN_ENV: &str = "AEGIS_GITLAB_WEBHOOK_TOKEN";
pub const BITBUCKET_SECRET_ENV: &str = "AEGIS_BITBUCKET_WEBHOOK_SECRET";
pub const BITBUCKET_DC_SECRET_ENV: &str = "AEGIS_BITBUCKET_DC_WEBHOOK_SECRET";
pub const AZURE_DEVOPS_SECRET_ENV: &str = "AEGIS_AZURE_DEVOPS_WEBHOOK_SECRET";

/// A Microsoft Entra service principal the Azure DevOps notifier is
/// (#643): [`AZURE_DEVOPS_COMMENT_TOKEN_ENV`] is then its client secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AzureServicePrincipal {
    pub tenant: String,
    pub client_id: String,
    pub authority: String,
}

impl AzureServicePrincipal {
    /// From [`AZURE_DEVOPS_TENANT_ENV`] and [`AZURE_DEVOPS_CLIENT_ID_ENV`],
    /// both set; none while either is unset or empty.
    pub fn from_env() -> Option<Self> {
        let var = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        Some(Self {
            tenant: var(AZURE_DEVOPS_TENANT_ENV)?,
            client_id: var(AZURE_DEVOPS_CLIENT_ID_ENV)?,
            authority: var(AZURE_DEVOPS_AUTHORITY_ENV)
                .unwrap_or_else(|| aegis_pr::ENTRA_AUTHORITY.to_owned()),
        })
    }

    /// An access token for its client secret `secret`, issued now.
    pub async fn token(&self, secret: &str) -> Result<String, String> {
        aegis_pr::entra_token(&self.authority, &self.tenant, &self.client_id, secret)
            .await
            .map_err(|e| e.to_string())
    }
}

/// The project path of a GitLab repo URL: what follows the host, without
/// `.git` (`https://gitlab.com/group/sub/app` → `group/sub/app`).
pub fn project_path(url: &str) -> Option<&str> {
    let path = url.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let after = path.split_once("://").map_or(path, |(_, r)| r);
    let (_, project) = after.split_once('/')?;
    project.contains('/').then_some(project)
}

/// `owner/name` of a repo URL (`https://github.com/owner/name`, with or
/// without `.git`).
/// The project and repository of an Azure Repos URL,
/// `…/<project>/_git/<repo>` (#636), by their names: `%20` read as a
/// space (#641).
pub fn azure_project_and_repo(url: &str) -> Option<(String, String)> {
    let path = url.trim_end_matches('/');
    let (front, repo) = path.rsplit_once("/_git/")?;
    let (_, project) = front.rsplit_once('/')?;
    Some((
        aegis_pr::azure_unescaped(project)?,
        aegis_pr::azure_unescaped(repo)?,
    ))
}

pub fn owner_and_name(url: &str) -> Option<(&str, &str)> {
    let path = url.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (rest, name) = path.rsplit_once('/')?;
    let owner = rest.rsplit('/').next()?;
    (!owner.is_empty() && !name.is_empty()).then_some((owner, name))
}

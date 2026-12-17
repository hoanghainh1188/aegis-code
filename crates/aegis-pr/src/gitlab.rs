//! Comments on a GitLab issue (REST API v4, Notes): the job's status for
//! whoever asked for it there (#168). GitLab.com or a self-hosted instance,
//! by its API root.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::PrError;
use crate::github::{MAX_PAGES, checked_api, plain_name};
use crate::http::{self, Keep};

/// A request to GitLab still running after this long fails.
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// GitLab subgroups nest up to 20 deep, under one top-level group.
pub(crate) const MAX_PATH_PARTS: usize = 21;

#[derive(Clone)]
pub struct GitLab {
    client: reqwest::Client,
    api: String,
    /// `group/sub/project`, percent-encoded as one path segment.
    project: String,
    /// `group/sub/project` as it is.
    path: String,
    token: String,
}

/// Written out so that `token` stays out of logs (#871).
impl std::fmt::Debug for GitLab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitLab")
            .field("api", &self.api)
            .field("path", &self.path)
            .field("token", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// An issue of the project (#252).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GitLabIssue {
    pub iid: u64,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub web_url: String,
}

/// A merge request opened by the agent (#252).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MergeRequest {
    pub iid: u64,
    pub web_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct IssueNote {
    pub id: u64,
}

#[derive(Debug, Deserialize)]
struct ApiError {
    #[serde(alias = "error")]
    message: serde_json::Value,
}

impl GitLab {
    /// `api` is `https://gitlab.com/api/v4` or a self-hosted instance's;
    /// `project` is its `path_with_namespace`.
    pub fn new(api: &str, project: &str, token: &str) -> Result<Self, PrError> {
        let parts: Vec<&str> = project.split('/').collect();
        if parts.len() < 2 || parts.len() > MAX_PATH_PARTS || !parts.iter().all(|p| plain_name(p)) {
            return Err(PrError::GitLab {
                status: 0,
                message: format!("`{project}` is not a project path"),
            });
        }
        let api = checked_api(api)?;
        // `PRIVATE-TOKEN` is not a header a redirect drops, as it does
        // `Authorization`: a redirect is followed on the same host only.
        let same_host = reqwest::redirect::Policy::custom(|attempt| {
            let first = attempt
                .previous()
                .first()
                .and_then(|u| u.host_str().map(str::to_owned));
            if attempt.previous().len() < 10 && first.as_deref() == attempt.url().host_str() {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        let client = reqwest::Client::builder()
            .user_agent("aegis-code")
            .timeout(HTTP_TIMEOUT)
            .redirect(same_host)
            .build()
            .map_err(|e| PrError::GitLab {
                status: 0,
                message: e.to_string(),
            })?;
        Ok(Self {
            client,
            api,
            project: parts.join("%2F"),
            path: project.to_owned(),
            token: token.to_owned(),
        })
    }

    /// Where the agent's branch for this project is pushed: the web host of
    /// the API root (`https://gitlab.com/api/v4` → `gitlab.com`), same
    /// project, same token (#252).
    pub fn remote(&self) -> Result<crate::Remote, PrError> {
        let rest = self
            .api
            .split_once("://")
            .map_or(self.api.as_str(), |(_, r)| r);
        let host = rest.split('/').next().unwrap_or(rest);
        crate::Remote::gitlab(host, &self.path, &self.token)
    }

    /// Issue `iid` of this project.
    pub async fn issue(&self, iid: u64) -> Result<GitLabIssue, PrError> {
        self.call(reqwest::Method::GET, &format!("issues/{iid}"), None)
            .await
    }

    /// Opens a merge request from `head` into `base`, a draft when `draft`
    /// (GitLab marks it by the title).
    pub async fn open_merge_request(
        &self,
        head: &crate::AgentBranch,
        base: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<MergeRequest, PrError> {
        let title = if draft {
            format!("Draft: {title}")
        } else {
            title.to_owned()
        };
        let request = json!({
            "source_branch": head.name(),
            "target_branch": base,
            "title": crate::masked(&title),
            "description": crate::masked(body),
            "remove_source_branch": false,
        });
        self.call(reqwest::Method::POST, "merge_requests", Some(&request))
            .await
    }

    /// Comments on issue `iid` of this project. The caller makes `body`
    /// inert.
    pub async fn comment_on_issue(&self, iid: u64, body: &str) -> Result<IssueNote, PrError> {
        self.call(
            reqwest::Method::POST,
            &format!("issues/{iid}/notes"),
            Some(&json!({ "body": crate::masked(body) })),
        )
        .await
    }

    /// `method` on `projects/<project>/<path>`, with `body` as JSON; the
    /// reply read as JSON.
    pub(crate) async fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<T, PrError> {
        let (status, text) = self.text(method, path, body).await?;
        serde_json::from_str(&text).map_err(|e| PrError::GitLab {
            status,
            message: format!("unexpected reply: {e}"),
        })
    }

    /// The project itself, `GET /projects/:id` (#331).
    pub(crate) async fn get_root<T: serde::de::DeserializeOwned>(&self) -> Result<T, PrError> {
        let url = format!("{}/projects/{}", self.api, self.project);
        let (status, text) = self.send(reqwest::Method::GET, &url, None).await?;
        serde_json::from_str(&text).map_err(|e| PrError::GitLab {
            status,
            message: format!("unexpected reply: {e}"),
        })
    }

    /// [`GitLab::call`]'s request, the reply as text (a job's log, #253).
    pub(crate) async fn text(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, String), PrError> {
        let url = format!("{}/projects/{}/{path}", self.api, self.project);
        self.send(method, &url, body).await
    }

    /// The items of the listing at `path`, page after page as
    /// `X-Next-Page` says, at most [`MAX_PAGES`] (#869).
    pub(crate) async fn pages<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<Vec<T>, PrError> {
        let url = format!("{}/projects/{}/{path}", self.api, self.project);
        let mut items = Vec::new();
        let mut page = 1u32;
        for _ in 0..MAX_PAGES {
            let (status, text, next) = self
                .send_paged(reqwest::Method::GET, &format!("{url}&page={page}"), None)
                .await?;
            let batch: Vec<T> = serde_json::from_str(&text).map_err(|e| PrError::GitLab {
                status,
                message: format!("unexpected reply: {e}"),
            })?;
            items.extend(batch);
            match next.and_then(|n| n.trim().parse::<u32>().ok()) {
                Some(n) if n > page => page = n,
                _ => break,
            }
        }
        Ok(items)
    }

    async fn send(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, String), PrError> {
        let (status, text, _) = self.send_paged(method, url, body).await?;
        Ok((status, text))
    }

    /// [`GitLab::send`], with the reply's `X-Next-Page`.
    async fn send_paged(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, String, Option<String>), PrError> {
        self.exchange(method, url, body, Keep::Whole).await
    }

    /// A job's log at `path` (#253): its end, at most
    /// [`crate::http::MAX_ANSWER_BYTES`].
    pub(crate) async fn log(&self, path: &str) -> Result<String, PrError> {
        let url = format!("{}/projects/{}/{path}", self.api, self.project);
        let (_, text, _) = self
            .exchange(reqwest::Method::GET, &url, None, Keep::Tail)
            .await?;
        Ok(text)
    }

    async fn exchange(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<&serde_json::Value>,
        keep: Keep,
    ) -> Result<(u16, String, Option<String>), PrError> {
        let mut request = self
            .client
            .request(method, url)
            .header("PRIVATE-TOKEN", &self.token);
        if let Some(body) = body {
            request = request.json(body);
        }
        let answer = http::exchange(request, keep)
            .await
            .map_err(|e| e.into_forge(|status, message| PrError::GitLab { status, message }))?;
        let status = answer.status;
        let next = answer
            .headers
            .get("x-next-page")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let text = answer.text;
        if !(200..300).contains(&status) {
            let message = serde_json::from_str::<ApiError>(&text)
                .map(|e| match e.message {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                })
                .unwrap_or_else(|_| text.chars().take(200).collect());
            return Err(PrError::GitLab { status, message });
        }
        Ok((status, text, next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #871: printed with `{:?}`, the client keeps its token to itself.
    #[test]
    fn debug_output_leaves_the_token_out() {
        let client = GitLab::new(
            "https://gitlab.example.com/api/v4",
            "acme/shop",
            "glpat-sekret-871",
        )
        .unwrap();
        let printed = format!("{client:?}");
        assert!(!printed.contains("glpat-sekret-871"), "{printed}");
        assert!(printed.contains("<redacted>"), "{printed}");
    }

    #[test]
    fn the_agents_branch_goes_to_the_web_host_of_the_api_root() {
        for (api, url) in [
            (
                "https://gitlab.com/api/v4",
                "https://gitlab.com/acme/app.git",
            ),
            (
                "https://git.acme.example/api/v4/",
                "https://git.acme.example/acme/app.git",
            ),
        ] {
            let gitlab = GitLab::new(api, "acme/app", "t").unwrap();
            assert_eq!(gitlab.remote().unwrap().url(), url, "{api}");
        }
    }
}

//! Where the agent's change goes: a pull request on GitHub or a merge
//! request on GitLab (#252) or a pull request on Bitbucket Cloud (#634)
//! or Data Center (#635) or Azure DevOps (#636), from a branch of the
//! same repository.

use crate::{
    AgentBranch, AzureDevOps, Bitbucket, BitbucketDataCenter, GitHub, GitLab, PrError, Remote,
};

#[derive(Debug, Clone)]
pub enum Forge {
    GitHub(GitHub),
    GitLab(GitLab),
    Bitbucket(Bitbucket),
    BitbucketDataCenter(BitbucketDataCenter),
    AzureDevOps(AzureDevOps),
}

impl Forge {
    /// Where the agent's branch is pushed.
    pub fn remote(&self) -> Result<Remote, PrError> {
        match self {
            Self::GitHub(github) => github.remote(),
            Self::GitLab(gitlab) => gitlab.remote(),
            Self::Bitbucket(bitbucket) => bitbucket.remote(),
            Self::BitbucketDataCenter(dc) => dc.remote(),
            Self::AzureDevOps(az) => az.remote(),
        }
    }

    /// Where the agent's branch is pushed, with a token asked for now
    /// (ADR 0017): what a push on the app path, or with a service
    /// principal's token (#643), needs.
    pub async fn remote_now(&self) -> Result<Remote, PrError> {
        match self {
            Self::GitHub(github) => github.remote_now().await,
            Self::GitLab(gitlab) => gitlab.remote(),
            Self::Bitbucket(bitbucket) => bitbucket.remote(),
            Self::BitbucketDataCenter(dc) => dc.remote(),
            Self::AzureDevOps(az) => az.remote_now().await,
        }
    }

    /// Comments on PR or MR `number` (#254). The caller makes `body` inert.
    pub async fn comment_on_request(&self, number: u64, body: &str) -> Result<(), PrError> {
        match self {
            Self::GitHub(github) => github.comment_on_issue(number, body).await.map(drop),
            Self::GitLab(gitlab) => gitlab.comment_on_merge_request(number, body).await,
            Self::Bitbucket(bitbucket) => bitbucket.comment_on_pull_request(number, body).await,
            Self::BitbucketDataCenter(dc) => dc.comment_on_pull_request(number, body).await,
            Self::AzureDevOps(az) => az.comment_on_pull_request(number, body).await,
        }
    }

    /// Moves PR or MR `number` onto `base` (#702). `base` must be a plain
    /// branch name.
    pub async fn retarget_request(&self, number: u64, base: &str) -> Result<(), PrError> {
        if !plain_branch(base) {
            return Err(PrError::InvalidBranch(base.to_owned()));
        }
        match self {
            Self::GitHub(github) => github.retarget_pull_request(number, base).await,
            Self::GitLab(gitlab) => gitlab.retarget_merge_request(number, base).await,
            Self::Bitbucket(bitbucket) => bitbucket.retarget_pull_request(number, base).await,
            Self::BitbucketDataCenter(dc) => dc.retarget_pull_request(number, base).await,
            Self::AzureDevOps(az) => az.retarget_pull_request(number, base).await,
        }
    }

    /// Opens a PR or MR from `head` into `base`; its web URL.
    pub async fn open_request(
        &self,
        head: &AgentBranch,
        base: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<String, PrError> {
        match self {
            Self::GitHub(github) => github
                .open_pull_request(head, base, title, body, draft)
                .await
                .map(|pr| pr.url),
            Self::GitLab(gitlab) => gitlab
                .open_merge_request(head, base, title, body, draft)
                .await
                .map(|mr| mr.web_url),
            Self::Bitbucket(bitbucket) => bitbucket
                .open_pull_request(head, base, title, body, draft)
                .await
                .map(|pr| pr.url),
            Self::BitbucketDataCenter(dc) => dc
                .open_pull_request(head, base, title, body, draft)
                .await
                .map(|pr| pr.url),
            Self::AzureDevOps(az) => az
                .open_pull_request(head, base, title, body, draft)
                .await
                .map(|pr| pr.url),
        }
    }
}

/// A branch name safe to send as a PR's base: no refs path, option or
/// range, nothing git would refuse.
fn plain_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.starts_with("refs/")
        && !name.contains("..")
        && !name.contains("//")
        && !name.contains("@{")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
}

/// The number of a PR or MR from its web URL (#702): the last segment of
/// its path, on every forge.
pub fn request_number(url: &str) -> Option<u64> {
    let path = url.split(['?', '#']).next()?.trim_end_matches('/');
    path.rsplit('/').next()?.parse().ok().filter(|n| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_base_is_a_plain_branch_name() {
        for ok in ["main", "agent/f7-model", "release/1.2"] {
            assert!(plain_branch(ok), "{ok}");
        }
        for bad in [
            "",
            "-f",
            "refs/heads/main",
            "a..b",
            "a b",
            "x@{1}",
            "a/",
            "/a",
            "a//b",
        ] {
            assert!(!plain_branch(bad), "{bad}");
        }
    }

    #[test]
    fn a_request_number_is_read_from_any_forge_url() {
        for (url, n) in [
            ("https://github.com/o/r/pull/41", Some(41)),
            ("https://gitlab.com/g/p/-/merge_requests/7/", Some(7)),
            ("https://bitbucket.org/w/r/pull-requests/3?x=1", Some(3)),
            ("https://dev.azure.com/o/p/_git/r/pullrequest/12", Some(12)),
            ("https://github.com/o/r/pull/x", None),
            ("https://github.com/o/r/pull/0", None),
        ] {
            assert_eq!(request_number(url), n, "{url}");
        }
    }
}

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PrError {
    #[error("not a remote the agent may push to: {0}")]
    InvalidRemote(String),

    #[error("the gate did not pass; nothing is pushed")]
    GateNotPassed,

    #[error("`{0}` is not a branch name a PR may target")]
    InvalidBranch(String),

    #[error("`{0}` is not a valid issue id for a branch name")]
    InvalidIssueId(String),

    #[error("git {args}: {message}")]
    Git { args: String, message: String },

    #[error("GitHub API {status}: {message}")]
    GitHub { status: u16, message: String },

    /// The GitHub App path (ADR 0017): its key, its installation, its
    /// token source. Never carries a token or the key.
    #[error("GitHub App: {0}")]
    App(String),

    #[error("cannot reach GitHub: {0}")]
    Http(String),

    /// `status` 0: the request did not get an answer.
    #[error("GitLab API {status}: {message}")]
    GitLab { status: u16, message: String },

    /// `status` 0: the request did not get an answer (#634).
    #[error("Bitbucket API {status}: {message}")]
    Bitbucket { status: u16, message: String },
    #[error("Azure DevOps API {status}: {message}")]
    AzureDevOps { status: u16, message: String },
}

impl PrError {
    /// Whether the forge was out of reach or turned the request away for
    /// now (no answer, 429, or a 5xx), on any forge (#870): what a job
    /// waits out with a backoff instead of failing on.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Http(_) => true,
            Self::GitHub { status, .. }
            | Self::GitLab { status, .. }
            | Self::Bitbucket { status, .. }
            | Self::AzureDevOps { status, .. } => *status == 0 || *status == 429 || *status >= 500,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #870: a 429 or a 5xx is for now on every forge alike.
    #[test]
    fn every_forge_is_transient_alike() {
        let forges: [fn(u16) -> PrError; 4] = [
            |status| PrError::GitHub {
                status,
                message: String::new(),
            },
            |status| PrError::GitLab {
                status,
                message: String::new(),
            },
            |status| PrError::Bitbucket {
                status,
                message: String::new(),
            },
            |status| PrError::AzureDevOps {
                status,
                message: String::new(),
            },
        ];
        for forge in forges {
            for status in [0, 429, 500, 502, 503, 504] {
                assert!(forge(status).is_transient(), "{}", forge(status));
            }
            for status in [400, 401, 403, 404, 409, 422] {
                assert!(!forge(status).is_transient(), "{}", forge(status));
            }
        }
        assert!(PrError::Http("down".into()).is_transient());
        assert!(!PrError::App("not installed".into()).is_transient());
    }
}

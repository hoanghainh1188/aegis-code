//! The platform as a service (ADR 0003 §1, #23): one binary whose role
//! (`api`, `worker` or `all`) picks what runs. The API takes jobs and
//! answers connectors and the dashboard; workers take jobs from the queue
//! in PostgreSQL and run each issue's lifecycle in its own worktree and
//! gate containers.

pub mod anomaly;
pub mod api;

// Split out in #831: the layer the API and the pages share, and the
// pages; under their old names so `aegis_server::auth`, `crate::web`…
// still name them.
pub use aegis_app::{
    auth, campaign, eol, feature_gate, github_app, memory, memory_learn, memory_sync, metrics,
    pause_all, repo_cli, repo_issue, repo_settings, runner, upgrade_job, when,
};
pub use aegis_web::{self as web, pilot_report, t};

pub mod cache_sweeper;
mod campaign_api;
pub mod chatops;
pub mod config;
pub mod database;
pub mod deprecations;
pub mod feature_restack;
pub mod lifecycle;
pub mod locale;
pub mod logs;
pub mod notifier;
pub mod secrets;
pub mod sonar;
pub mod tenant_cli;
pub mod tracker;
#[cfg(unix)]
pub mod umask;
pub mod webhook;
pub mod worker;

/// What a process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Api,
    Worker,
    All,
}

impl Role {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "api" => Some(Self::Api),
            "worker" => Some(Self::Worker),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub fn serves_api(self) -> bool {
        matches!(self, Self::Api | Self::All)
    }

    pub fn runs_jobs(self) -> bool {
        matches!(self, Self::Worker | Self::All)
    }
}

//! What the API and the pages of the platform share (#831): sign-in and
//! roles, the jobs a person or a service asks for, the upgrade campaigns,
//! the repo memories and the forges' settings. `aegis-server` serves the
//! API and the webhooks with it, `aegis-web` the pages.

pub mod api;
pub mod auth;
pub mod campaign;
pub mod config;
pub mod eol;
pub mod feature_gate;
pub mod forge;
pub mod github_app;
pub mod memory;
pub mod memory_learn;
pub mod memory_sync;
pub mod metrics;
pub mod pause_all;
pub mod repo_cli;
pub mod repo_issue;
pub mod repo_settings;
pub mod runner;
pub mod upgrade_job;
pub mod when;

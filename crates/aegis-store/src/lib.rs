//! Durable platform state in PostgreSQL (ADR 0003 §2, #22): repos, jobs,
//! their runs, the job queue, webhook deliveries, and the ledger behind
//! [`aegis_ledger::LedgerStore`]; users, sessions, roles and the audit log
//! (#29); repos' monthly budgets (#31); the records behind the dashboard's
//! KPIs (#170); the Sonar warnings each polled batch took (#27).
//!
//! Queries are checked against the schema at compile time; `.sqlx/` at the
//! workspace root lets the crate build without a database. Every list is
//! paged ([`Page`]).

mod ams;
mod anomalies;
mod audit;
mod budget;
mod campaigns;
mod claim;
mod clones;
mod dag;
mod deliveries;
mod deprecations;
mod design_gate;
mod epic;
mod error;
mod installations;
mod instance_pause;
mod jobs;
mod kpi;
mod ledger;
mod memory;
mod page;
mod pause;
mod plans;
mod polls;
mod pool;
mod preflights;
mod queue;
mod repos;
mod restacks;
mod reviews;
mod scoped;
mod shadow;
mod sonar;
mod stats;
mod tenants;
mod tokens;
mod tx;
mod types;
mod user_list;
mod users;
mod webhook_log;

#[cfg(feature = "testing")]
pub mod testing;

use std::str::FromStr;
use std::sync::Arc;

use sqlx::PgPool;
use sqlx::postgres::PgConnectOptions;

pub use ams::{AmsReport, AmsRow};
pub use anomalies::{AnomalyLimits, AnomalySkipped, FIX_SUFFIX as ANOMALY_FIX_SUFFIX, NewAnomaly};
pub use audit::{Actor, AuditEntry, AuditFilter};
pub use budget::{BUDGET_SPENT, BudgetRules, BudgetState, RepoBudget};
pub use campaigns::{
    Campaign, CampaignConsumer, CampaignId, CampaignState, MAX_CAMPAIGN_CONSUMERS, NewCampaign,
};
pub use clones::{CloneState, MAX_CLONE_LOG_BYTES, RepoClone};
pub use dag::{JobLinks, MAX_SUB_JOBS};
pub use design_gate::{
    Approval, DeliveryMode, MAX_FEEDBACK_CHARS, PlannedJob, RevisionRequest, sub_job_ledger_key,
};
pub use epic::{EPIC_BUDGET_SPENT, EpicBudget};
pub use error::StoreError;
pub use installations::{
    AppOnRepo, Installation, InstallationSeen, RepoSelection, binding_refusal,
};
pub use instance_pause::{INSTANCE_PAUSED, InstancePause, InstancePaused, PauseLevel};
pub use kpi::{KpiJob, KpiRecord};
pub use ledger::PgLedger;
pub use memory::{
    EmbeddingSpace, GIT_SOURCE_PREFIX, GitSync, MemoryId, MemoryKind, MemoryScope, MemoryToEmbed,
    NearQuery, NewRepoMemory, RecallScores, RecalledMemory, RepoMemory, fuse,
};
pub use page::{Page, PageOf};
pub use pause::{Paused, REPO_PAUSED, RepoPause};
pub use plans::{FeaturePlan, MAX_PLAN_BYTES};
pub use pool::PoolSettings;
pub use preflights::{
    MAX_PREFLIGHT_ITEMS, PREFLIGHT_STALE_AFTER, PreflightItem, PreflightState, RepoPreflight,
};
pub use queue::{AttemptEnd, Claim, Lease, MAX_DIAGNOSIS_CHARS, MAX_PATCH_BYTES, Patch};
pub use restacks::Restack;
pub use reviews::{DEFAULT_MAX_REVIEW_ROUNDS, pr_issue_ref};
pub use sonar::MAX_BATCH_WARNINGS;
pub use stats::{PRIORITY_LEVELS, PriorityStats, QueueStats};
pub use tenants::{LOCALES as TENANT_LOCALES, TENANT_BUDGET_SPENT, Tenant, TenantBudget, TenantId};
pub use tokens::{MAX_PERSONAL_TOKENS, MAX_TOKEN_DAYS, PersonalToken, ServiceToken};
pub use types::{
    ActorKind, Delivered, Job, JobEnd, JobFilter, JobId, JobSource, JobStatus, ModeName,
    NewDelivery, NewJob, NewRepo, Repo, RepoId, RepoRole, Run, RunEnd, RunId, RunStatus,
    SlaPriority, User, UserId, UserKind, WebhookOutcome, WebhookSource,
};
pub use user_list::UserSummary;
pub use users::{LiveSession, PendingLogin, RepoMember, Session, TokenHash};
pub use webhook_log::{BadSignatures, NewWebhookEvent, WebhookEvent};

/// The schema's migrations, expand/contract (`docs/runbook`): an older
/// binary must start on a schema a newer one expanded, as a rollback does
/// (#176). So migrations applied but unknown to this binary are let be;
/// one it knows whose checksum changed still stops it.
/// Every pooled connection opens as `aegis_tenant` (#849): neither the
/// tables' owner nor a superuser, so Row-Level Security holds all the
/// platform's queries, its own work included, which says so with
/// `app.scope`. `RESET ROLE` comes back to it.
fn under_rls(options: PgConnectOptions) -> PgConnectOptions {
    options.options([("role", "aegis_tenant")])
}

fn migrator() -> sqlx::migrate::Migrator {
    let mut migrator = sqlx::migrate!();
    migrator.set_ignore_missing(true);
    migrator
}

#[derive(Debug, Clone)]
pub struct Store {
    pool: PgPool,
    /// How monthly budgets apply (#31); [`BudgetRules::default`] until
    /// [`Store::with_budget`].
    budget: Arc<BudgetRules>,
    /// Review rounds a PR may have (#243).
    max_review_rounds: u32,
    /// How long a queued job waits before it is claimed as if one SLA level
    /// higher (#524), so none waits for ever behind newer `P1`s.
    sla_aging: std::time::Duration,
    /// Which embedding dimensions pgvector searches (#655).
    vectors: Arc<memory::VectorIndexes>,
    /// Whom this handle works for (#832, #847, #849): the platform's own
    /// work ([`Store::system`]), some tenants ([`Store::for_tenants`]), or
    /// unscoped: what a fresh connection gives, which sees every tenant
    /// until the contract migration and none after.
    scope: scoped::Scope,
}

impl Store {
    /// Connects with [`PoolSettings::default`] and brings the schema up
    /// to date.
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        Self::connect_pooled(url, &PoolSettings::default()).await
    }

    /// Connects with the server's `[database]` pool (#823) and brings the
    /// schema up to date.
    pub async fn connect_pooled(url: &str, pool: &PoolSettings) -> Result<Self, StoreError> {
        let options = PgConnectOptions::from_str(url)?;
        Self::connect_with_pool(options, pool).await
    }

    pub async fn connect_with(options: PgConnectOptions) -> Result<Self, StoreError> {
        Self::connect_with_pool(options, &PoolSettings::default()).await
    }

    pub async fn connect_with_pool(
        options: PgConnectOptions,
        pool: &PoolSettings,
    ) -> Result<Self, StoreError> {
        pool.check()?;
        // The schema is brought up as the user itself, the tables' owner:
        // on a new database `aegis_tenant` is not there yet.
        let mut owner = sqlx::ConnectOptions::connect(&options).await?;
        migrator().run(&mut owner).await?;
        sqlx::Connection::close(owner).await?;
        let pool = pool.options().connect_with(under_rls(options)).await?;
        Ok(Self {
            pool,
            budget: Arc::default(),
            max_review_rounds: reviews::DEFAULT_MAX_REVIEW_ROUNDS,
            sla_aging: queue::DEFAULT_SLA_AGING,
            vectors: Arc::default(),
            scope: scoped::Scope::Unset,
        })
    }

    /// New connections use `url` (a rotated password, #30); open ones
    /// keep theirs until the pool replaces them.
    pub fn set_url(&self, url: &str) -> Result<(), StoreError> {
        self.pool
            .set_connect_options(under_rls(PgConnectOptions::from_str(url)?));
        Ok(())
    }

    /// The same store, working for `tenant` only (#832).
    pub fn for_tenant(&self, tenant: TenantId) -> Self {
        self.for_tenants(&[tenant])
    }

    /// The same store, working for `tenants` only (#847): every query it
    /// runs, in a transaction or not, is held by Postgres' Row-Level
    /// Security to those tenants' repos and their rows, whatever its
    /// `WHERE` says. No tenant at all: it sees none of them.
    pub fn for_tenants(&self, tenants: &[TenantId]) -> Self {
        Self {
            scope: scoped::Scope::Tenants(tenants.into()),
            ..self.clone()
        }
    }

    /// The same store, working for the platform itself (#849): the worker,
    /// webhooks, the CLI and platform admins. Postgres lets it see every
    /// tenant, as it tells it so on each query (`app.scope`).
    pub fn system(&self) -> Self {
        Self {
            scope: scoped::Scope::System,
            ..self.clone()
        }
    }

    /// The same store, unscoped: whom it works for is left to the code
    /// that holds it, as a request's router state, from which each signed-in
    /// handler takes its user's store. Fail-closed once the contract
    /// migration lands; until then it sees every tenant.
    pub fn unscoped(&self) -> Self {
        Self {
            scope: scoped::Scope::Unset,
            ..self.clone()
        }
    }

    /// Whether this handle works for the platform itself.
    pub fn is_system(&self) -> bool {
        matches!(self.scope, scoped::Scope::System)
    }

    /// The tenants [`Store::for_tenants`] holds this handle to; `None`:
    /// the platform's own work, or an unscoped handle.
    pub fn scope(&self) -> Option<&[TenantId]> {
        match &self.scope {
            scoped::Scope::Tenants(tenants) => Some(tenants),
            scoped::Scope::Unset | scoped::Scope::System => None,
        }
    }

    /// Opens a transaction held as this handle works.
    pub(crate) async fn begin(
        &self,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, StoreError> {
        tx::begin(&self.pool, self.scope.hold()).await
    }

    /// A connection held as this handle works, for one query or a few.
    pub(crate) async fn db(&self) -> Result<scoped::Db, StoreError> {
        scoped::Db::acquire(&self.pool, self.scope.hold()).await
    }

    /// The ledger in this database, held to the store's tenants (#848).
    pub fn ledger(&self) -> PgLedger {
        PgLedger::held_to(self.pool.clone(), self.scope.clone())
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

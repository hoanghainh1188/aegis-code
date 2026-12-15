//! All integration tests of this crate, one test binary (#812): one link
//! instead of one per file. Each file below is a module.

mod ams;
mod anomalies;
mod campaigns;
mod claim_tenants;
mod deliveries;
mod feature_dag;
mod feature_plans;
mod installations;
mod instance_pause;
mod jobs;
mod kpi;
mod ledger;
mod memory;
mod memory_curation;
mod memory_sync;
mod migrate;
mod pause;
mod polls;
mod preflights;
mod queue;
mod repo_modes;
mod reviews;
mod sla_queue;
mod sonar;
mod system_scope;
mod tenant_job_rls;
mod tenant_rls;
mod tenants;
mod tokens;
mod users;

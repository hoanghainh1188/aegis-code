//! #848: the tables that know their tenant only through a job (runs, the
//! ledger, job plans and patches, memory embeddings…) are held to it too.
//! Each row carries its job's repo, set by a trigger from the row's own
//! job, so a tenant neither sees nor writes another tenant's rows there.

use aegis_ledger::{IssueId, IssueKind, IssueRecord, LedgerEvent, LedgerStore};
use aegis_store::testing::test_db;
use aegis_store::{
    Actor, Job, JobSource, ModeName, NewJob, NewRepo, Page, RepoId, Store, TenantId,
};

/// "new row violates row-level security policy".
const RLS_REFUSED: &str = "42501";

async fn tenant(s: &Store, slug: &str) -> TenantId {
    s.create_tenant_by(slug, slug, &Actor::cli())
        .await
        .unwrap()
        .id
}

async fn repo_in(s: &Store, slug: &str, tenant: TenantId) -> RepoId {
    let repo = NewRepo {
        slug: slug.into(),
        url: format!("https://github.com/example/{slug}"),
        default_branch: "main".into(),
        language: "rust".into(),
        mode: ModeName::POC,
        max_concurrent_jobs: 1,
        config: serde_json::json!({}),
    };
    s.create_repo_in_by(&repo, tenant, &Actor::cli())
        .await
        .unwrap()
        .id
}

async fn job(s: &Store, repo: RepoId, n: u32) -> Job {
    s.create_job(&NewJob {
        repo_id: repo,
        issue_ref: format!("example/r{}#{n}", repo.0),
        ledger_key: IssueId::parse(format!("r{}-{n}", repo.0)).unwrap(),
        source: JobSource::Github,
        priority: None,
        sla_deadline: None,
    })
    .await
    .unwrap()
}

fn classified() -> LedgerEvent {
    LedgerEvent::Classified {
        kind: IssueKind::Bug,
    }
}

/// Tenants `a` (two jobs) and `b` (one job), each job with a run and two
/// ledger events, written by the platform as the worker would; and a CLI
/// run's ledger, with no job.
async fn two_tenants_with_runs(s: &Store) -> (TenantId, TenantId, Job, Job) {
    let a = tenant(s, "acme").await;
    let b = tenant(s, "globex").await;
    let ra = repo_in(s, "acme-api", a).await;
    let rb = repo_in(s, "globex-api", b).await;
    let jobs = [
        job(s, ra, 1).await,
        job(s, ra, 2).await,
        job(s, rb, 1).await,
    ];
    let ledger = s.ledger();
    for j in &jobs {
        s.start_run(j.id).await.unwrap();
        ledger.append(&j.ledger_key, &classified()).await.unwrap();
        ledger.append(&j.ledger_key, &classified()).await.unwrap();
    }
    let cli = IssueId::parse("cli-run").unwrap();
    ledger.append(&cli, &classified()).await.unwrap();
    let [a_job, _, b_job] = jobs;
    (a, b, a_job, b_job)
}

#[tokio::test]
async fn rows_reached_through_a_job_are_seen_by_its_tenant_only() {
    let Some(db) = test_db().await else { return };
    let (a, b, _, _) = two_tenants_with_runs(&db.store).await;

    assert_eq!(db.count_as(a, "SELECT count(*) FROM runs").await, 2);
    assert_eq!(db.count_as(b, "SELECT count(*) FROM runs").await, 1);
    assert_eq!(
        db.count_as(a, "SELECT count(*) FROM ledger_events").await,
        4
    );
    assert_eq!(
        db.count_as(b, "SELECT count(*) FROM ledger_events").await,
        2
    );
    // A CLI run's ledger has no job, so no repo: no tenant's.
    assert_eq!(
        db.count_as(
            a,
            "SELECT count(*) FROM ledger_events WHERE ledger_key = 'cli-run'"
        )
        .await,
        0
    );
    // The platform, held to no tenant, still reads it.
    let events = db
        .store
        .ledger()
        .events(&IssueId::parse("cli-run").unwrap())
        .await;
    assert_eq!(events.unwrap().len(), 1);
    db.drop().await;
}

#[tokio::test]
async fn a_tenant_cannot_write_rows_for_another_tenants_job() {
    let Some(db) = test_db().await else { return };
    let (a, _, a_job, b_job) = two_tenants_with_runs(&db.store).await;
    let refused = |done: Result<u64, sqlx::Error>| match done {
        Err(sqlx::Error::Database(e)) => e.code().as_deref() == Some(RLS_REFUSED),
        _ => false,
    };

    // Its own job takes a new run.
    let own = db
        .execute_as(
            a,
            format!(
                "INSERT INTO runs (job_id, attempt, status, ended_at) \
                 VALUES ({}, 2, 'failed', now())",
                a_job.id.0
            ),
        )
        .await;
    assert_eq!(own.unwrap(), 1);
    // Another tenant's job does not: the trigger finds no job it may see.
    let other = db
        .execute_as(
            a,
            format!(
                "INSERT INTO runs (job_id, attempt, status, ended_at) \
                 VALUES ({}, 2, 'failed', now())",
                b_job.id.0
            ),
        )
        .await;
    assert!(refused(other), "a run on another tenant's job");
    // Naming its own repo does not help: the trigger sets the job's.
    let claimed = db
        .execute_as(
            a,
            format!(
                "INSERT INTO ledger_events (ledger_key, event, repo_id) \
                 VALUES ('{}', '{{\"event\":\"classified\",\"kind\":\"bug\"}}', {})",
                b_job.ledger_key.as_str(),
                a_job.repo_id.0
            ),
        )
        .await;
    assert!(refused(claimed), "an event on another tenant's ledger");
    // And another tenant's rows are out of sight, so nothing to change.
    let touched = db
        .execute_as(
            a,
            format!(
                "DELETE FROM ledger_events WHERE ledger_key = '{}'",
                b_job.ledger_key.as_str()
            ),
        )
        .await;
    assert_eq!(touched.unwrap(), 0);
    db.drop().await;
}

#[tokio::test]
async fn a_store_for_a_tenant_reads_its_jobs_runs_and_ledger_only() {
    let Some(db) = test_db().await else { return };
    let (a, _, a_job, b_job) = two_tenants_with_runs(&db.store).await;
    let held = db.store.for_tenant(a);

    let runs = |job| held.list_runs(job, Page::first(50));
    assert_eq!(runs(a_job.id).await.unwrap().items.len(), 1);
    assert!(runs(b_job.id).await.unwrap().items.is_empty());
    // Its ledger is held too: what the job page reads.
    assert_eq!(
        held.ledger().events(&a_job.ledger_key).await.unwrap().len(),
        2
    );
    assert!(
        held.ledger()
            .events(&b_job.ledger_key)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        held.ledger()
            .issues()
            .await
            .unwrap()
            .iter()
            .all(|k| k != &b_job.ledger_key)
    );
    // So is a record read through the store.
    held.ledger()
        .save_record(&IssueRecord::from_events(b_job.ledger_key.clone(), &[]))
        .await
        .expect_err("a record on another tenant's ledger");
    db.drop().await;
}

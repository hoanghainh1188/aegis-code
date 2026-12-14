//! #832: Row-Level Security keeps tenants apart in Postgres itself. A
//! transaction held to one tenant sees and changes that tenant's repos and
//! their rows only, even through a query that forgot its `WHERE
//! tenant_id`; the platform's own work, held to no tenant, sees them all.

use aegis_ledger::IssueId;
use aegis_store::testing::test_db;
use aegis_store::{
    Actor, JobSource, ModeName, NewJob, NewRepo, PoolSettings, RepoId, Store, StoreError, TenantId,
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

async fn job(s: &Store, repo: RepoId, n: u32) {
    s.create_job(&NewJob {
        repo_id: repo,
        issue_ref: format!("example/r{}#{n}", repo.0),
        ledger_key: IssueId::parse(format!("r{}-{n}", repo.0)).unwrap(),
        source: JobSource::Github,
        priority: None,
        sla_deadline: None,
    })
    .await
    .unwrap();
}

/// Tenants `a` (one repo, two jobs) and `b` (one repo, one job).
async fn two_tenants(s: &Store) -> (TenantId, RepoId, TenantId, RepoId) {
    let a = tenant(s, "acme").await;
    let b = tenant(s, "globex").await;
    let ra = repo_in(s, "acme-api", a).await;
    let rb = repo_in(s, "globex-api", b).await;
    job(s, ra, 1).await;
    job(s, ra, 2).await;
    job(s, rb, 1).await;
    (a, ra, b, rb)
}

#[tokio::test]
async fn a_query_without_its_where_sees_only_its_tenant() {
    let Some(db) = test_db().await else { return };
    let (a, _, b, _) = two_tenants(&db.store).await;

    assert_eq!(db.count_as(a, "SELECT count(*) FROM repos").await, 1);
    assert_eq!(db.count_as(b, "SELECT count(*) FROM repos").await, 1);
    assert_eq!(db.count_as(a, "SELECT count(*) FROM jobs").await, 2);
    assert_eq!(db.count_as(b, "SELECT count(*) FROM jobs").await, 1);
    // The platform's rows (no repo) are no tenant's.
    assert_eq!(
        db.count_as(a, "SELECT count(*) FROM audit_log WHERE repo_id IS NULL")
            .await,
        0
    );
    assert!(
        db.count_as(a, "SELECT count(*) FROM audit_log").await > 0,
        "its own repo's audit rows are its"
    );
    // A tenant with no repos sees none, `default`'s neither.
    let empty = tenant(&db.store, "initech").await;
    assert_eq!(db.count_as(empty, "SELECT count(*) FROM repos").await, 0);
    assert_eq!(db.count_as(empty, "SELECT count(*) FROM jobs").await, 0);
    db.drop().await;
}

#[tokio::test]
async fn a_tenant_cannot_change_another_tenants_rows() {
    let Some(db) = test_db().await else { return };
    let (a, ra, b, rb) = two_tenants(&db.store).await;

    // Out of sight: nothing to change.
    let touched = db
        .execute_as(
            a,
            format!("UPDATE jobs SET reason = 'x' WHERE repo_id = {}", rb.0),
        )
        .await
        .unwrap();
    assert_eq!(touched, 0);
    let deleted = db
        .execute_as(
            a,
            format!("DELETE FROM repo_roles WHERE repo_id = {}", rb.0),
        )
        .await
        .unwrap();
    assert_eq!(deleted, 0);

    // Nor can its own repo be handed to another tenant.
    let moved = db
        .execute_as(
            a,
            format!("UPDATE repos SET tenant_id = {} WHERE id = {}", b.0, ra.0),
        )
        .await
        .unwrap_err();
    assert_eq!(
        moved.as_database_error().and_then(|e| e.code()).as_deref(),
        Some(RLS_REFUSED),
        "{moved}"
    );
    assert_eq!(db.store.repo(ra).await.unwrap().unwrap().tenant_id, a);
    db.drop().await;
}

#[tokio::test]
async fn a_store_for_a_tenant_finds_only_its_repos() {
    let Some(db) = test_db().await else { return };
    let (a, ra, _, rb) = two_tenants(&db.store).await;
    let scoped = db.store.for_tenant(a);
    assert_eq!(scoped.scope(), Some(a));

    let refused = scoped.pause_repo_by(rb, None, false, &Actor::cli()).await;
    assert!(
        matches!(refused, Err(StoreError::NotFound(_))),
        "{refused:?}"
    );
    assert!(db.store.repo_pause(rb).await.unwrap().is_none());

    // Its own repo: the pause, the jobs' reason and the audit row all land.
    scoped
        .pause_repo_by(ra, Some("upgrade"), false, &Actor::cli())
        .await
        .unwrap();
    assert!(db.store.repo_pause(ra).await.unwrap().is_some());
    assert!(
        db.store
            .audit_actions()
            .await
            .unwrap()
            .contains(&"repo.pause".to_string())
    );
    db.drop().await;
}

#[tokio::test]
async fn a_pooled_connection_goes_back_held_to_no_tenant() {
    let Some(db) = test_db().await else { return };
    let (a, ra, _, rb) = two_tenants(&db.store).await;
    // One connection: the tenant's transaction and the platform's work
    // after it share it.
    let one = PoolSettings {
        max_connections: 1,
        ..PoolSettings::default()
    };
    let store = Store::connect_with_pool(db.options(), &one).await.unwrap();

    store
        .for_tenant(a)
        .pause_repo_by(ra, None, false, &Actor::cli())
        .await
        .unwrap();
    // Held to no tenant again: the other tenant's repo is there.
    store
        .pause_repo_by(rb, None, false, &Actor::cli())
        .await
        .unwrap();
    assert!(store.repo_pause(rb).await.unwrap().is_some());
    store.close().await;
    db.drop().await;
}

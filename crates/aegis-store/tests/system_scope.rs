//! #849: the platform's own work says so (`Store::system`, `app.scope`),
//! and every pooled connection runs as `aegis_tenant`, under Row-Level
//! Security. A query that says neither its tenants nor that it is the
//! platform's sees nothing once `app.rls_strict` is on, as the test
//! databases are and every server will be after the contract migration.

use aegis_ledger::IssueId;
use aegis_store::testing::test_db;
use aegis_store::{
    Actor, JobFilter, JobSource, ModeName, NewJob, NewRepo, Page, PoolSettings, Store,
};
use sqlx::{ConnectOptions, Connection};

async fn a_repo_with_a_job(s: &Store) {
    let repo = s
        .create_repo_by(
            &NewRepo {
                slug: "api".into(),
                url: "https://github.com/example/api".into(),
                default_branch: "main".into(),
                language: "rust".into(),
                mode: ModeName::POC,
                max_concurrent_jobs: 1,
                config: serde_json::json!({}),
            },
            &Actor::cli(),
        )
        .await
        .unwrap();
    s.create_job(&NewJob {
        repo_id: repo.id,
        issue_ref: "example/api#1".into(),
        ledger_key: IssueId::parse("api-1").unwrap(),
        source: JobSource::Github,
        priority: None,
        sla_deadline: None,
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn an_unscoped_store_sees_nothing_and_the_system_sees_everything() {
    let Some(db) = test_db().await else { return };
    a_repo_with_a_job(&db.store).await;
    let unscoped = db.store.unscoped();
    let jobs = |s: Store| async move {
        s.list_jobs(&JobFilter::default(), Page::first(50))
            .await
            .unwrap()
            .items
            .len()
    };

    assert!(db.store.is_system());
    assert_eq!(jobs(db.store.clone()).await, 1);
    assert_eq!(jobs(unscoped.clone()).await, 0);
    assert!(unscoped.repo_by_slug("api").await.unwrap().is_none());
    // And it cannot write where it cannot see.
    assert!(
        unscoped
            .create_job(&NewJob {
                repo_id: db.store.repo_by_slug("api").await.unwrap().unwrap().id,
                issue_ref: "example/api#2".into(),
                ledger_key: IssueId::parse("api-2").unwrap(),
                source: JobSource::Github,
                priority: None,
                sla_deadline: None,
            })
            .await
            .is_err()
    );
    db.drop().await;
}

#[tokio::test]
async fn the_pool_runs_as_the_tenant_role_and_strictness_is_a_switch() {
    let Some(db) = test_db().await else { return };
    a_repo_with_a_job(&db.store).await;
    let mut conn = db
        .options()
        .options([("role", "aegis_tenant")])
        .connect()
        .await
        .unwrap();
    let count = |sql: &'static str| sqlx::query_scalar::<_, i64>(sql);

    // Strict (the test database's setting): nothing without a scope.
    assert_eq!(
        count("SELECT count(*) FROM repos")
            .fetch_one(&mut conn)
            .await
            .unwrap(),
        0
    );
    // An older server's session, before the contract: every row.
    sqlx::raw_sql("SET app.rls_strict = 'off'")
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        count("SELECT count(*) FROM repos")
            .fetch_one(&mut conn)
            .await
            .unwrap(),
        1
    );
    // The platform's own work, strict or not: every row.
    sqlx::raw_sql("SET app.rls_strict = 'on'; SET app.scope = 'system'")
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        count("SELECT count(*) FROM repos")
            .fetch_one(&mut conn)
            .await
            .unwrap(),
        1
    );
    // A tenant set wins over the system scope.
    sqlx::raw_sql("SET app.tenant_ids = '{}'")
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        count("SELECT count(*) FROM jobs")
            .fetch_one(&mut conn)
            .await
            .unwrap(),
        0
    );
    conn.close().await.unwrap();
    db.drop().await;
}

#[tokio::test]
async fn a_pooled_connection_comes_back_from_the_system_unscoped() {
    let Some(db) = test_db().await else { return };
    a_repo_with_a_job(&db.store).await;
    // One connection, shared by the platform's queries and the unscoped.
    let one = PoolSettings {
        max_connections: 1,
        ..PoolSettings::default()
    };
    let store = Store::connect_with_pool(db.options(), &one).await.unwrap();
    for _ in 0..5 {
        assert!(store.system().repo_by_slug("api").await.unwrap().is_some());
        assert!(store.repo_by_slug("api").await.unwrap().is_none());
    }
    store.close().await;
    db.drop().await;
}

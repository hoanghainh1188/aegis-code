//! For tests (feature `testing`): a fresh database per test on the server
//! named by `AEGIS_TEST_DATABASE_URL`. Without it the tests are skipped,
//! unless `AEGIS_REQUIRE_POSTGRES=1` (CI), where a missing server is a
//! failure.

use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::Store;
use sqlx::postgres::PgConnectOptions;
use sqlx::{AssertSqlSafe, ConnectOptions, Connection};

/// A tenant's claim lock held by a test (#830).
pub struct TenantClaimLock {
    conn: sqlx::PgConnection,
    tenant: crate::TenantId,
}

impl TenantClaimLock {
    /// Releases the lock and closes its connection.
    pub async fn release(mut self) {
        sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1, $2))")
            .bind(crate::claim::TENANT_LOCK)
            .bind(self.tenant.0)
            .execute(&mut self.conn)
            .await
            .expect("release the tenant's claim lock");
        self.conn.close().await.expect("close");
    }
}

pub struct TestDb {
    pub store: Store,
    admin: PgConnectOptions,
    name: String,
}

/// `None` (after saying so) when no server is configured.
pub async fn test_db() -> Option<TestDb> {
    let Ok(url) = std::env::var("AEGIS_TEST_DATABASE_URL") else {
        assert!(
            std::env::var("AEGIS_REQUIRE_POSTGRES").as_deref() != Ok("1"),
            "AEGIS_REQUIRE_POSTGRES=1 but AEGIS_TEST_DATABASE_URL is not set"
        );
        eprintln!("skipped: set AEGIS_TEST_DATABASE_URL to run the Postgres tests");
        return None;
    };
    static NEXT: AtomicU32 = AtomicU32::new(0);
    // Process, test and clock: unique even with other machines on the
    // same server.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let name = format!(
        "aegis_test_{}_{}_{nanos}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let admin = PgConnectOptions::from_str(&url).expect("AEGIS_TEST_DATABASE_URL");
    let mut conn = admin.connect().await.expect("connect to the test server");
    // The name is ours (`aegis_test_…`), not input.
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut conn)
        .await
        .expect("create the test database");
    // Fail-closed as every server will be (#849): a query that says
    // neither its tenants nor that it is the platform's sees nothing.
    sqlx::raw_sql(AssertSqlSafe(format!(
        "ALTER DATABASE {name} SET app.rls_strict = 'on'"
    )))
    .execute(&mut conn)
    .await
    .expect("make the test database fail-closed");
    conn.close().await.unwrap();
    let store = Store::connect_with(admin.clone().database(&name))
        .await
        .expect("connect and migrate")
        .system();
    Some(TestDb { store, admin, name })
}

impl TestDb {
    /// Runs `sql` as the platform's own user would: for what the store's
    /// API does not offer, such as trying to change the audit log.
    pub async fn raw(&self, sql: &'static str) -> Result<u64, sqlx::Error> {
        // The user itself, not the pool's `aegis_tenant` (#849): the
        // tables' owner, who may change them.
        let mut owner = self.options().connect().await?;
        let done = sqlx::raw_sql(sql).execute(&mut owner).await;
        owner.close().await?;
        done.map(|r| r.rows_affected())
    }

    /// Counts with `sql` (`SELECT count(*) …`) in a transaction held to
    /// `tenant` (#832), as [`Store::for_tenant`] runs its own: a query
    /// that forgot its `WHERE tenant_id`, to see what Postgres lets out.
    pub async fn count_as(&self, tenant: crate::TenantId, sql: &'static str) -> i64 {
        let mut tx = crate::tx::begin(&self.store.pool, crate::scoped::Hold::Tenants(&[tenant]))
            .await
            .expect("open a tenant's transaction");
        let n = sqlx::query_scalar(sql)
            .fetch_one(&mut *tx)
            .await
            .expect("count");
        tx.commit().await.expect("commit");
        n
    }

    /// Runs `sql` in a transaction held to `tenant` (#832), committed
    /// when it succeeds.
    pub async fn execute_as(
        &self,
        tenant: crate::TenantId,
        sql: String,
    ) -> Result<u64, sqlx::Error> {
        let mut tx = crate::tx::begin(&self.store.pool, crate::scoped::Hold::Tenants(&[tenant]))
            .await
            .expect("open a tenant's transaction");
        let done = sqlx::raw_sql(AssertSqlSafe(sql)).execute(&mut *tx).await;
        match done {
            Ok(r) => {
                tx.commit().await?;
                Ok(r.rows_affected())
            }
            Err(e) => {
                tx.rollback().await?;
                Err(e)
            }
        }
    }

    /// `tenant`'s claim lock (#830), held as a claim in progress would
    /// until [`TenantClaimLock::release`].
    pub async fn hold_tenant_claims(&self, tenant: crate::TenantId) -> TenantClaimLock {
        let mut conn = self.options().connect().await.expect("connect");
        sqlx::query("SELECT pg_advisory_lock(hashtextextended($1, $2))")
            .bind(crate::claim::TENANT_LOCK)
            .bind(tenant.0)
            .execute(&mut conn)
            .await
            .expect("take the tenant's claim lock");
        TenantClaimLock { conn, tenant }
    }

    /// How to connect to this database, as another process would.
    pub fn options(&self) -> PgConnectOptions {
        self.admin.clone().database(&self.name)
    }

    /// Drops the database. A failed test leaves its database behind; CI's
    /// server is thrown away, a local one can drop `aegis_test_*` by hand.
    pub async fn drop(self) {
        self.store.close().await;
        let mut conn = self.admin.connect().await.unwrap();
        sqlx::raw_sql(AssertSqlSafe(format!(
            "DROP DATABASE {} WITH (FORCE)",
            self.name
        )))
        .execute(&mut conn)
        .await
        .unwrap();
    }
}

//! The connection a store's query runs on (#847). For a store held to
//! tenants ([`crate::Store::for_tenants`]) the connection takes the role
//! `aegis_tenant` and `app.tenant_ids` for the session, so Postgres'
//! Row-Level Security holds every query on it, not only transactions.
//! Before the connection goes back to the pool both are reset, off the
//! caller's path; a store held to no tenant (the worker, webhooks) pays
//! nothing more than the pool's own acquire.

use std::ops::{Deref, DerefMut};

use sqlx::pool::PoolConnection;
use sqlx::{AssertSqlSafe, PgConnection, PgPool, Postgres};

use crate::{StoreError, TenantId};

/// The tenants as Postgres reads an array: `{1,2}`.
pub(crate) fn tenant_array(tenants: &[TenantId]) -> String {
    let ids: Vec<String> = tenants.iter().map(|t| t.0.to_string()).collect();
    format!("{{{}}}", ids.join(","))
}

/// A pooled connection, held to `tenants` while it is out of the pool.
pub(crate) struct Db {
    conn: Option<PoolConnection<Postgres>>,
    scoped: bool,
}

impl Db {
    pub(crate) async fn acquire(
        pool: &PgPool,
        tenants: Option<&[TenantId]>,
    ) -> Result<Self, StoreError> {
        let mut conn = pool.acquire().await?;
        let Some(tenants) = tenants else {
            return Ok(Self {
                conn: Some(conn),
                scoped: false,
            });
        };
        // One round trip. The array is made of integers, not input.
        let sql = format!(
            "SELECT set_config('app.tenant_ids', '{}', false); SET ROLE aegis_tenant",
            tenant_array(tenants)
        );
        if let Err(error) = sqlx::raw_sql(AssertSqlSafe(sql)).execute(&mut *conn).await {
            // Half set or not at all: never back into the pool.
            conn.close_on_drop();
            return Err(error.into());
        }
        Ok(Self {
            conn: Some(conn),
            scoped: true,
        })
    }
}

impl Deref for Db {
    type Target = PgConnection;

    fn deref(&self) -> &PgConnection {
        self.conn.as_ref().expect("a connection until dropped")
    }
}

impl DerefMut for Db {
    fn deref_mut(&mut self) -> &mut PgConnection {
        self.conn.as_mut().expect("a connection until dropped")
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let Some(mut conn) = self.conn.take() else {
            return;
        };
        if !self.scoped {
            return;
        }
        // The connection goes back to the pool only once it is held to no
        // tenant again; without a runtime to reset it, it is closed.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            conn.close_on_drop();
            return;
        };
        runtime.spawn(async move {
            let reset = sqlx::raw_sql("RESET ROLE; RESET app.tenant_ids")
                .execute(&mut *conn)
                .await;
            if let Err(error) = reset {
                tracing::warn!(%error, "a tenant's connection was not reset; closing it");
                conn.close_on_drop();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tenants_are_written_as_a_postgres_array() {
        assert_eq!(tenant_array(&[]), "{}");
        assert_eq!(tenant_array(&[TenantId(1), TenantId(42)]), "{1,42}");
    }
}

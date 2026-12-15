//! The connection a store's query runs on (#847, #849). Every pooled
//! connection already runs as the role `aegis_tenant`, under Postgres'
//! Row-Level Security. For a store held to tenants
//! ([`crate::Store::for_tenants`]) it takes `app.tenant_ids` for the
//! session, and for the platform's own work ([`crate::Store::system`])
//! `app.scope = 'system'`; so the policies hold every query on it, not only
//! transactions. Before the connection goes back to the pool that is reset,
//! off the caller's path. An unscoped store sets nothing.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use sqlx::pool::PoolConnection;
use sqlx::{AssertSqlSafe, PgConnection, PgPool, Postgres};

use crate::{StoreError, TenantId};

/// The tenants as Postgres reads an array: `{1,2}`.
pub(crate) fn tenant_array(tenants: &[TenantId]) -> String {
    let ids: Vec<String> = tenants.iter().map(|t| t.0.to_string()).collect();
    format!("{{{}}}", ids.join(","))
}

/// What a store works for: what [`Hold`] its queries take.
#[derive(Debug, Clone, Default)]
pub(crate) enum Scope {
    #[default]
    Unset,
    System,
    Tenants(Arc<[TenantId]>),
}

impl Scope {
    pub(crate) fn hold(&self) -> Hold<'_> {
        match self {
            Scope::Unset => Hold::Unset,
            Scope::System => Hold::System,
            Scope::Tenants(tenants) => Hold::Tenants(tenants),
        }
    }
}

/// What a store's queries are held to in Postgres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hold<'a> {
    /// Nothing set: every row until the contract migration, none after.
    Unset,
    /// The platform's own work, which sees every tenant.
    System,
    /// These tenants only; none at all sees nothing.
    Tenants(&'a [TenantId]),
}

impl Hold<'_> {
    /// What sets the hold: `false` for the session, `true` for the
    /// current transaction only. One round trip; the array is made of
    /// integers, not input. `SET ROLE` keeps a connection opened without
    /// the role (a superuser's) under the policies too.
    pub(crate) fn set_sql(self, local: bool) -> Option<String> {
        let (role, scope) = if local {
            ("SET LOCAL ROLE aegis_tenant", "true")
        } else {
            ("SET ROLE aegis_tenant", "false")
        };
        match self {
            Hold::Unset => None,
            Hold::System => Some(format!(
                "SELECT set_config('app.scope', 'system', {scope}); {role}"
            )),
            Hold::Tenants(tenants) => Some(format!(
                "SELECT set_config('app.tenant_ids', '{}', {scope}); {role}",
                tenant_array(tenants)
            )),
        }
    }
}

/// A pooled connection, held as its store says while out of the pool.
pub(crate) struct Db {
    conn: Option<PoolConnection<Postgres>>,
    scoped: bool,
}

impl Db {
    pub(crate) async fn acquire(pool: &PgPool, hold: Hold<'_>) -> Result<Self, StoreError> {
        let mut conn = pool.acquire().await?;
        let Some(sql) = hold.set_sql(false) else {
            return Ok(Self {
                conn: Some(conn),
                scoped: false,
            });
        };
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
        // The connection goes back to the pool only once it is held to
        // nothing again; without a runtime to reset it, it is closed.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            conn.close_on_drop();
            return;
        };
        runtime.spawn(async move {
            // `RESET ROLE`: back to the role the connection opened with.
            let reset = sqlx::raw_sql("RESET ROLE; RESET app.tenant_ids; RESET app.scope")
                .execute(&mut *conn)
                .await;
            if let Err(error) = reset {
                tracing::warn!(%error, "a scoped connection was not reset; closing it");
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

//! How a transaction ends (#328). Dropping a [`Transaction`] only queues
//! its ROLLBACK, which the pool sends later from a task of its own; until
//! then its row locks stay, and `claim_job` (`SKIP LOCKED`) skips a job a
//! refused call had locked. So every transaction ends here: committed, or
//! rolled back and waited for before the call returns.

use sqlx::{PgPool, Postgres, Transaction};

use crate::{StoreError, TenantId};

/// Opens a transaction; for a `tenant`, one Postgres holds to that
/// tenant's rows (#832): `app.tenant_id` set and the role `aegis_tenant`
/// taken, both for this transaction only, so the pooled connection goes
/// back as it came.
pub(crate) async fn begin(
    pool: &PgPool,
    tenant: Option<TenantId>,
) -> Result<Transaction<'static, Postgres>, StoreError> {
    let mut tx = pool.begin().await?;
    if let Some(tenant) = tenant {
        let scoped = scope(&mut tx, tenant).await;
        if let Err(error) = scoped {
            return end(tx, Err(error)).await;
        }
    }
    Ok(tx)
}

async fn scope(tx: &mut Transaction<'_, Postgres>, tenant: TenantId) -> Result<(), StoreError> {
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.0.to_string())
        .execute(&mut **tx)
        .await?;
    // Not the tables' owner nor a superuser: the policies hold for it.
    sqlx::query("SET LOCAL ROLE aegis_tenant")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// What a transaction's work gives back, and whether to keep its writes.
pub(crate) enum Done<T> {
    Commit(T),
    /// The work's answer stands, its writes do not.
    Discard(T),
}

/// Ends `tx` as `work` says. On an error the rollback runs before the
/// error is returned; should the rollback fail too, the connection is
/// broken, the pool closes it and the server drops its locks.
pub(crate) async fn end<T>(
    tx: Transaction<'_, Postgres>,
    work: Result<Done<T>, StoreError>,
) -> Result<T, StoreError> {
    match work {
        Ok(Done::Commit(value)) => {
            tx.commit().await?;
            Ok(value)
        }
        Ok(Done::Discard(value)) => {
            tx.rollback().await?;
            Ok(value)
        }
        Err(error) => {
            if let Err(rollback) = tx.rollback().await {
                tracing::warn!(%error, %rollback, "rollback after a store error failed");
            }
            Err(error)
        }
    }
}

/// [`end`] for work that keeps its writes whenever it succeeds.
pub(crate) async fn commit<T>(
    tx: Transaction<'_, Postgres>,
    work: Result<T, StoreError>,
) -> Result<T, StoreError> {
    end(tx, work.map(Done::Commit)).await
}

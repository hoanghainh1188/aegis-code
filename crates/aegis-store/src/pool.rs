//! How many connections the store keeps to PostgreSQL, and for how long
//! (#823): the server's `[database]` section, so that a deployment sizes
//! its pools to its database's `max_connections` and its own load.

use std::time::Duration;

use sqlx::postgres::PgPoolOptions;

use crate::StoreError;

/// The pool of one process. [`PoolSettings::default`] is what every
/// process had before #823: at most 10 connections, none kept open idle,
/// 30 s to wait for one, idle ones closed after 10 minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolSettings {
    /// The most connections open at once.
    pub max_connections: u32,
    /// Connections kept open even when idle; at most `max_connections`.
    pub min_connections: u32,
    /// How long a query waits for a free connection before it fails.
    pub acquire_timeout: Duration,
    /// An idle connection above `min_connections` is closed after this;
    /// `None`: kept open.
    pub idle_timeout: Option<Duration>,
}

impl Default for PoolSettings {
    fn default() -> Self {
        Self {
            max_connections: 10,
            min_connections: 0,
            acquire_timeout: Duration::from_secs(30),
            idle_timeout: Some(Duration::from_secs(10 * 60)),
        }
    }
}

impl PoolSettings {
    /// Settings a pool can run with: at least one connection, no more kept
    /// idle than allowed open, and a wait for one longer than zero.
    pub fn check(&self) -> Result<(), StoreError> {
        if self.max_connections == 0 {
            return Err(StoreError::Invalid {
                field: "max_connections",
                message: "must be at least 1".into(),
            });
        }
        if self.min_connections > self.max_connections {
            return Err(StoreError::Invalid {
                field: "min_connections",
                message: format!(
                    "{} is above max_connections ({})",
                    self.min_connections, self.max_connections
                ),
            });
        }
        if self.acquire_timeout.is_zero() {
            return Err(StoreError::Invalid {
                field: "acquire_timeout",
                message: "must be longer than zero".into(),
            });
        }
        Ok(())
    }

    pub(crate) fn options(&self) -> PgPoolOptions {
        PgPoolOptions::new()
            .max_connections(self.max_connections)
            .min_connections(self.min_connections)
            .acquire_timeout(self.acquire_timeout)
            .idle_timeout(self.idle_timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_the_pool_before_823() {
        let pool = PoolSettings::default();
        assert_eq!(pool.max_connections, 10);
        assert!(pool.check().is_ok());
        let options = pool.options();
        assert_eq!(options.get_max_connections(), 10);
        assert_eq!(options.get_min_connections(), 0);
        assert_eq!(options.get_acquire_timeout(), Duration::from_secs(30));
        assert_eq!(options.get_idle_timeout(), Some(Duration::from_secs(600)));
    }

    #[test]
    fn a_pool_it_cannot_run_with_is_refused() {
        let base = PoolSettings::default();
        for (bad, field) in [
            (
                PoolSettings {
                    max_connections: 0,
                    min_connections: 0,
                    ..base
                },
                "max_connections",
            ),
            (
                PoolSettings {
                    min_connections: 11,
                    ..base
                },
                "min_connections",
            ),
            (
                PoolSettings {
                    acquire_timeout: Duration::ZERO,
                    ..base
                },
                "acquire_timeout",
            ),
        ] {
            match bad.check() {
                Err(StoreError::Invalid { field: f, .. }) => assert_eq!(f, field),
                other => panic!("{bad:?}: {other:?}"),
            }
        }
        let kept_open = PoolSettings {
            min_connections: 10,
            idle_timeout: None,
            ..base
        };
        assert!(kept_open.check().is_ok());
        assert_eq!(kept_open.options().get_idle_timeout(), None);
    }
}

//! `[database]` in `config/server.toml` (#823): the pool each process
//! keeps to PostgreSQL. API and worker Pods each open up to
//! `max_connections`, so their sum over all replicas must stay under the
//! database's own `max_connections`.

use std::time::Duration;

use aegis_store::PoolSettings;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseSection {
    /// The most connections this process opens at once.
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    /// Connections kept open even when idle.
    #[serde(default)]
    pub min_connections: u32,
    /// How long a query waits for a free connection before it fails.
    #[serde(default = "default_acquire_timeout_s")]
    pub acquire_timeout_s: u64,
    /// An idle connection above `min_connections` is closed after this.
    /// 0: kept open.
    #[serde(default = "default_idle_timeout_s")]
    pub idle_timeout_s: u64,
}

impl Default for DatabaseSection {
    fn default() -> Self {
        toml::from_str("").expect("every field has a default")
    }
}

fn default_max_connections() -> u32 {
    PoolSettings::default().max_connections
}

fn default_acquire_timeout_s() -> u64 {
    PoolSettings::default().acquire_timeout.as_secs()
}

fn default_idle_timeout_s() -> u64 {
    PoolSettings::default()
        .idle_timeout
        .map_or(0, |idle| idle.as_secs())
}

impl DatabaseSection {
    pub fn pool(&self) -> PoolSettings {
        PoolSettings {
            max_connections: self.max_connections,
            min_connections: self.min_connections,
            acquire_timeout: Duration::from_secs(self.acquire_timeout_s),
            idle_timeout: (self.idle_timeout_s > 0)
                .then(|| Duration::from_secs(self.idle_timeout_s)),
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if self.acquire_timeout_s == 0 {
            return Err("database: acquire_timeout_s must be at least 1".into());
        }
        self.pool().check().map_err(|e| format!("database: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_out_it_is_the_pool_before_823() {
        let section = DatabaseSection::default();
        assert_eq!(section.max_connections, 10);
        assert_eq!(section.min_connections, 0);
        assert_eq!(section.acquire_timeout_s, 30);
        assert_eq!(section.idle_timeout_s, 600);
        assert_eq!(section.pool(), PoolSettings::default());
        assert!(section.check().is_ok());
    }

    #[test]
    fn its_settings_reach_the_pool() {
        let section: DatabaseSection = toml::from_str(
            "max_connections = 40\nmin_connections = 4\nacquire_timeout_s = 5\nidle_timeout_s = 0\n",
        )
        .unwrap();
        assert!(section.check().is_ok());
        assert_eq!(
            section.pool(),
            PoolSettings {
                max_connections: 40,
                min_connections: 4,
                acquire_timeout: Duration::from_secs(5),
                idle_timeout: None,
            }
        );
    }

    #[test]
    fn a_pool_it_cannot_run_with_is_refused() {
        for (bad, says) in [
            ("max_connections = 0\n", "max_connections"),
            (
                "max_connections = 4\nmin_connections = 5\n",
                "min_connections",
            ),
            ("acquire_timeout_s = 0\n", "acquire_timeout_s"),
        ] {
            let section: DatabaseSection = toml::from_str(bad).unwrap();
            let err = section.check().unwrap_err();
            assert!(
                err.starts_with("database: ") && err.contains(says),
                "{bad}: {err}"
            );
        }
        assert!(toml::from_str::<DatabaseSection>("max_conns = 4\n").is_err());
    }
}

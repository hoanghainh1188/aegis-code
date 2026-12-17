//! A repo's error spike settings (`repos.config.apm_anomaly`, #706): read
//! with the rest of its settings when it is registered (#899), so a
//! mistake is refused then, and by the server, which checks the repo on
//! this schedule.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::SpikeRules;

/// A repo's error spike settings (`repos.config.apm_anomaly`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnomalyConfig {
    /// Seconds between two checks of the repo: 300 to 86 400.
    #[serde(default = "default_every_s")]
    pub every_s: u64,
    /// The window counted: 5 to 1440 minutes.
    #[serde(default = "default_window_minutes")]
    pub window_minutes: u32,
    /// How far back the baseline window is: 1 to 30 days.
    #[serde(default = "default_baseline_days")]
    pub baseline_days: u32,
    /// A type at least this many times its baseline is a spike.
    #[serde(default = "default_ratio")]
    pub ratio: f64,
    /// Fewer errors than this in the window are never a spike.
    #[serde(default = "default_min_count")]
    pub min_count: u64,
    /// Spikes diagnosed per repo in any 24 hours: 1 to 50.
    #[serde(default = "default_max_jobs_per_day")]
    pub max_jobs_per_day: u32,
    /// A fingerprint diagnosed within this many days is not diagnosed
    /// again: 0 to 90.
    #[serde(default = "default_dedupe_days")]
    pub dedupe_days: u32,
    /// Where a spike's report goes (3/3): the job's page only, or also a
    /// new issue of the repo on GitHub, where `/aegis fix` asks for a fix.
    #[serde(default)]
    pub report_to: ReportTo,
}

/// Where a spike's report goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportTo {
    /// The job's page (the dashboard) only.
    #[default]
    Dashboard,
    /// Also an issue opened on the repo's GitHub.
    Github,
}

fn default_every_s() -> u64 {
    900
}
fn default_window_minutes() -> u32 {
    60
}
fn default_baseline_days() -> u32 {
    7
}
fn default_ratio() -> f64 {
    SpikeRules::default().ratio
}
fn default_min_count() -> u64 {
    SpikeRules::default().min_count
}
fn default_max_jobs_per_day() -> u32 {
    3
}
fn default_dedupe_days() -> u32 {
    7
}

impl AnomalyConfig {
    pub fn rules(&self) -> SpikeRules {
        SpikeRules {
            ratio: self.ratio,
            min_count: self.min_count,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        let range = |ok: bool, what: &str| if ok { Ok(()) } else { Err(what.to_owned()) };
        range(
            (300..=86_400).contains(&self.every_s),
            "apm_anomaly.every_s must be 300 to 86400",
        )?;
        range(
            (5..=1_440).contains(&self.window_minutes),
            "apm_anomaly.window_minutes must be 5 to 1440",
        )?;
        range(
            (1..=30).contains(&self.baseline_days),
            "apm_anomaly.baseline_days must be 1 to 30",
        )?;
        range(
            (1..=50).contains(&self.max_jobs_per_day),
            "apm_anomaly.max_jobs_per_day must be 1 to 50",
        )?;
        range(
            self.dedupe_days <= 90,
            "apm_anomaly.dedupe_days must be 0 to 90",
        )?;
        self.rules().check().map_err(|e| e.to_string())
    }

    pub fn every(&self) -> Duration {
        Duration::from_secs(self.every_s)
    }

    /// How long a diagnosed fingerprint is not diagnosed again.
    pub fn dedupe(&self) -> Duration {
        Duration::from_secs(u64::from(self.dedupe_days) * 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_have_defaults_and_are_checked() {
        let config: AnomalyConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(config.every_s, 900);
        assert_eq!(config.window_minutes, 60);
        assert_eq!(config.rules(), SpikeRules::default());
        assert_eq!(config.max_jobs_per_day, 3);
        assert_eq!(config.dedupe(), Duration::from_secs(7 * 86_400));
        assert_eq!(config.report_to, ReportTo::Dashboard);
        let github: AnomalyConfig = serde_json::from_str(r#"{"report_to": "github"}"#).unwrap();
        assert_eq!(github.report_to, ReportTo::Github);
        assert!(serde_json::from_str::<AnomalyConfig>(r#"{"report_to": "jira"}"#).is_err());
        assert!(config.check().is_ok());
        for bad in [
            r#"{"every_s": 60}"#,
            r#"{"window_minutes": 2}"#,
            r#"{"baseline_days": 0}"#,
            r#"{"max_jobs_per_day": 0}"#,
            r#"{"dedupe_days": 365}"#,
            r#"{"ratio": 0.5}"#,
            r#"{"min_count": 0}"#,
        ] {
            let config: AnomalyConfig = serde_json::from_str(bad).unwrap();
            assert!(config.check().is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<AnomalyConfig>(r#"{"every": 60}"#).is_err());
    }

    #[test]
    fn the_settings_go_back_as_they_were_read() {
        let config: AnomalyConfig =
            serde_json::from_str(r#"{"every_s": 600, "report_to": "github"}"#).unwrap();
        let back: AnomalyConfig =
            serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
        assert_eq!(back, config);
    }
}

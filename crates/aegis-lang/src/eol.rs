//! Runtime and framework End-of-Life (EOL) detection and comparison (#707).
//!
//! Reads the primary runtime and framework versions declared by a repository
//! according to its [`Language`] profile (from either a working tree or a bare
//! git clone), compares them against an `endoflife.date`-compatible catalog,
//! and flags components that are already EOL or approaching EOL within a
//! configurable warning window.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::Language;

/// Calendar date (`YYYY-MM-DD`) with exact day-difference arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct YmdDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl YmdDate {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().split('-');
        let year: i32 = parts.next()?.parse().ok()?;
        let month: u32 = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;
        if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// Current UTC calendar date from the system clock.
    pub fn today_utc() -> Self {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Self::from_days_since_epoch(secs.div_euclid(86_400))
    }

    /// Signed day difference `self - other` (`> 0` when `self` is later).
    pub fn days_since(self, other: Self) -> i64 {
        self.days_since_epoch() - other.days_since_epoch()
    }

    /// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
    fn days_since_epoch(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = i64::from(self.month);
        let d = i64::from(self.day);
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// Howard Hinnant's days-to-civil algorithm (days since 1970-01-01).
    fn from_days_since_epoch(z: i64) -> Self {
        let z = z + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = mp + if mp < 10 { 3 } else { -9 };
        let year = (y + i64::from(m <= 2)) as i32;
        Self {
            year,
            month: m as u32,
            day: d as u32,
        }
    }
}

impl fmt::Display for YmdDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// Whether a detected component is a language runtime or a framework.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentKind {
    Runtime,
    Framework,
}

impl ComponentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::Framework => "framework",
        }
    }
}

/// A runtime or framework version detected in a repository (#707).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedComponent {
    /// Canonical `endoflife.date` product slug (e.g. `python`, `nodejs`,
    /// `rust`, `dotnet`, `java`, `go`, `php`, `kotlin`, `django`,
    /// `spring-boot`, `nextjs`, `laravel`).
    pub product: String,
    pub kind: ComponentKind,
    /// Raw version string read from the repository (e.g. `3.8.18`, `net6.0`).
    pub version: String,
    /// Normalized release cycle matching `endoflife.date` (e.g. `3.8`, `6.0`).
    pub cycle: String,
    /// Repository-relative file where the version was found.
    pub source: String,
    /// Ecosystem package name for CVE-lane upgrades (e.g. `django`, `next`,
    /// `org.springframework.boot:spring-boot-starter-parent`, or the runtime
    /// slug when upgrading a runtime).
    pub package: String,
}

/// `eol` field in `endoflife.date` JSON: either a `YYYY-MM-DD` string or a
/// boolean (`true` = already EOL with unknown date, `false` = no EOL date set).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EolValue {
    Date(String),
    Flag(bool),
}

/// One release cycle entry in `endoflife.date` JSON format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EolCycle {
    pub cycle: String,
    pub eol: EolValue,
    #[serde(default)]
    pub latest: Option<String>,
    #[serde(default)]
    pub lts: Option<EolValue>,
}

/// Collection of `endoflife.date` release cycles keyed by product slug.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EolCatalog {
    pub products: BTreeMap<String, Vec<EolCycle>>,
}

impl EolCatalog {
    /// Parses a bundled JSON catalog mapping product slugs to `EolCycle` arrays:
    /// `{ "python": [ { "cycle": "3.8", "eol": "2024-10-07", ... } ] }`.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let products: BTreeMap<String, Vec<EolCycle>> =
            serde_json::from_str(text).map_err(|e| format!("invalid EOL catalog JSON: {e}"))?;
        Ok(Self { products })
    }

    /// Inserts or replaces one product's cycles from an `endoflife.date`
    /// `/api/<product>.json` array payload.
    pub fn insert_product_json(&mut self, product: &str, text: &str) -> Result<(), String> {
        let cycles: Vec<EolCycle> = serde_json::from_str(text)
            .map_err(|e| format!("invalid EOL JSON for `{product}`: {e}"))?;
        self.products.insert(product.to_ascii_lowercase(), cycles);
        Ok(())
    }

    /// Merges entries from `other`, overwriting products present in `other`.
    pub fn merge(&mut self, other: Self) {
        for (k, v) in other.products {
            self.products.insert(k.to_ascii_lowercase(), v);
        }
    }

    /// Built-in offline baseline of common runtimes and frameworks so
    /// air-gapped on-premise deployments work out of the box and can override
    /// or mirror newer data via configuration.
    pub fn builtin() -> Self {
        let json = r#"{
          "python": [
            {"cycle": "3.13", "eol": "2029-10-31", "latest": "3.13.3"},
            {"cycle": "3.12", "eol": "2028-10-31", "latest": "3.12.9"},
            {"cycle": "3.11", "eol": "2027-10-31", "latest": "3.11.11"},
            {"cycle": "3.10", "eol": "2026-10-31", "latest": "3.10.16"},
            {"cycle": "3.9",  "eol": "2025-10-31", "latest": "3.9.21"},
            {"cycle": "3.8",  "eol": "2024-10-07", "latest": "3.8.20"},
            {"cycle": "3.7",  "eol": "2023-06-27", "latest": "3.7.17"},
            {"cycle": "2.7",  "eol": "2020-01-01", "latest": "2.7.18"}
          ],
          "nodejs": [
            {"cycle": "24", "eol": "2028-04-30", "latest": "24.0.0", "lts": true},
            {"cycle": "22", "eol": "2027-04-30", "latest": "22.14.0", "lts": true},
            {"cycle": "20", "eol": "2026-04-30", "latest": "20.19.0", "lts": true},
            {"cycle": "18", "eol": "2025-04-30", "latest": "18.20.8", "lts": true},
            {"cycle": "16", "eol": "2023-09-11", "latest": "16.20.2", "lts": true},
            {"cycle": "14", "eol": "2023-04-30", "latest": "14.21.3", "lts": true}
          ],
          "rust": [
            {"cycle": "1.90", "eol": false,        "latest": "1.90.0"},
            {"cycle": "1.88", "eol": false,        "latest": "1.88.0"},
            {"cycle": "1.85", "eol": "2026-06-01", "latest": "1.85.1"},
            {"cycle": "1.80", "eol": "2025-09-05", "latest": "1.80.1"},
            {"cycle": "1.75", "eol": "2024-12-28", "latest": "1.75.0"},
            {"cycle": "1.70", "eol": "2024-06-01", "latest": "1.70.0"}
          ],
          "dotnet": [
            {"cycle": "10.0", "eol": "2028-11-14", "latest": "10.0.0", "lts": true},
            {"cycle": "9.0",  "eol": "2026-11-10", "latest": "9.0.3"},
            {"cycle": "8.0",  "eol": "2026-11-10", "latest": "8.0.14", "lts": true},
            {"cycle": "7.0",  "eol": "2024-05-14", "latest": "7.0.20"},
            {"cycle": "6.0",  "eol": "2024-11-12", "latest": "6.0.36", "lts": true},
            {"cycle": "3.1",  "eol": "2022-12-13", "latest": "3.1.32", "lts": true}
          ],
          "java": [
            {"cycle": "25", "eol": "2033-09-30", "latest": "25.0.0", "lts": true},
            {"cycle": "21", "eol": "2029-09-30", "latest": "21.0.6", "lts": true},
            {"cycle": "17", "eol": "2027-10-31", "latest": "17.0.14", "lts": true},
            {"cycle": "11", "eol": "2024-10-31", "latest": "11.0.26", "lts": true},
            {"cycle": "8",  "eol": "2026-12-31", "latest": "8u442",  "lts": true}
          ],
          "go": [
            {"cycle": "1.25", "eol": "2027-02-28", "latest": "1.25.0"},
            {"cycle": "1.24", "eol": "2026-02-28", "latest": "1.24.2"},
            {"cycle": "1.23", "eol": "2025-08-31", "latest": "1.23.8"},
            {"cycle": "1.22", "eol": "2025-02-28", "latest": "1.22.12"},
            {"cycle": "1.21", "eol": "2024-08-13", "latest": "1.21.13"},
            {"cycle": "1.20", "eol": "2024-02-06", "latest": "1.20.14"}
          ],
          "php": [
            {"cycle": "8.4", "eol": "2028-12-31", "latest": "8.4.5"},
            {"cycle": "8.3", "eol": "2027-12-31", "latest": "8.3.19"},
            {"cycle": "8.2", "eol": "2026-12-31", "latest": "8.2.28"},
            {"cycle": "8.1", "eol": "2025-12-31", "latest": "8.1.32"},
            {"cycle": "8.0", "eol": "2023-11-26", "latest": "8.0.30"},
            {"cycle": "7.4", "eol": "2022-11-28", "latest": "7.4.33"}
          ],
          "kotlin": [
            {"cycle": "2.1", "eol": false,        "latest": "2.1.20"},
            {"cycle": "2.0", "eol": "2026-12-01", "latest": "2.0.21"},
            {"cycle": "1.9", "eol": "2025-05-21", "latest": "1.9.25"},
            {"cycle": "1.8", "eol": "2024-07-06", "latest": "1.8.22"}
          ],
          "django": [
            {"cycle": "5.2", "eol": "2028-04-30", "latest": "5.2.0", "lts": true},
            {"cycle": "5.1", "eol": "2025-12-01", "latest": "5.1.7"},
            {"cycle": "4.2", "eol": "2026-04-30", "latest": "4.2.20", "lts": true},
            {"cycle": "4.1", "eol": "2023-12-01", "latest": "4.1.13"},
            {"cycle": "3.2", "eol": "2024-04-01", "latest": "3.2.25", "lts": true}
          ],
          "spring-boot": [
            {"cycle": "3.4", "eol": "2025-11-30", "latest": "3.4.4"},
            {"cycle": "3.3", "eol": "2025-06-30", "latest": "3.3.10"},
            {"cycle": "3.2", "eol": "2024-12-31", "latest": "3.2.12"},
            {"cycle": "2.7", "eol": "2023-11-24", "latest": "2.7.18"}
          ],
          "nextjs": [
            {"cycle": "15", "eol": "2026-10-31", "latest": "15.2.4"},
            {"cycle": "14", "eol": "2025-10-26", "latest": "14.2.25"},
            {"cycle": "13", "eol": "2024-10-25", "latest": "13.5.6"},
            {"cycle": "12", "eol": "2024-02-26", "latest": "12.3.4"}
          ],
          "laravel": [
            {"cycle": "12", "eol": "2027-02-24", "latest": "12.3.0"},
            {"cycle": "11", "eol": "2026-03-12", "latest": "11.44.2"},
            {"cycle": "10", "eol": "2025-02-04", "latest": "10.48.28"},
            {"cycle": "9",  "eol": "2024-02-06", "latest": "9.52.16"}
          ]
        }"#;
        Self::from_json(json).expect("builtin EOL catalog is valid JSON")
    }
}

/// EOL status of a detected component on a given date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EolStatus {
    Expired { days_overdue: i64 },
    ExpiringSoon { days_left: i64 },
    Supported,
}

/// One EOL alert for a detected component (#707).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EolFinding {
    pub component: DetectedComponent,
    /// ISO `YYYY-MM-DD` EOL date (or `"expired"` when catalog only sets `eol: true`).
    pub eol_date: String,
    pub status: EolStatus,
    /// Suggested target version from a still-supported cycle in the catalog.
    pub recommended_version: Option<String>,
    /// True when upgrading to `recommended_version` crosses a major version.
    pub is_major_upgrade: bool,
}

impl EolFinding {
    /// Major runtime upgrades must never run automatically without explicit
    /// human approval (#707).
    pub fn requires_approval(&self) -> bool {
        self.component.kind == ComponentKind::Runtime && self.is_major_upgrade
    }
}

/// Compares `components` against `catalog` as of `today`, returning findings
/// that are already EOL or will reach EOL within `warn_days`.
pub fn check_eol(
    components: &[DetectedComponent],
    catalog: &EolCatalog,
    today: YmdDate,
    warn_days: i64,
) -> Vec<EolFinding> {
    let mut findings = Vec::new();
    for comp in components {
        let Some(cycles) = catalog.products.get(&comp.product.to_ascii_lowercase()) else {
            continue;
        };
        let Some(matched) = find_cycle(cycles, &comp.cycle) else {
            continue;
        };
        let (eol_date, status) = match &matched.eol {
            EolValue::Flag(false) => continue,
            EolValue::Flag(true) => ("expired".to_owned(), EolStatus::Expired { days_overdue: 0 }),
            EolValue::Date(date_str) => {
                let Some(eol) = YmdDate::parse(date_str) else {
                    continue;
                };
                let diff = eol.days_since(today);
                if diff <= 0 {
                    (
                        eol.to_string(),
                        EolStatus::Expired {
                            days_overdue: -diff,
                        },
                    )
                } else if diff <= warn_days {
                    (eol.to_string(), EolStatus::ExpiringSoon { days_left: diff })
                } else {
                    continue;
                }
            }
        };
        let current_major = major_number(&comp.cycle);
        let recommended_version = recommend_version(cycles, today, warn_days, current_major);
        let is_major_upgrade = recommended_version
            .as_deref()
            .and_then(major_number)
            .zip(current_major)
            .is_some_and(|(target, cur)| target > cur);
        findings.push(EolFinding {
            component: comp.clone(),
            eol_date,
            status,
            recommended_version,
            is_major_upgrade,
        });
    }
    findings
}

fn find_cycle<'a>(cycles: &'a [EolCycle], cycle: &str) -> Option<&'a EolCycle> {
    if let Some(exact) = cycles.iter().find(|c| c.cycle == cycle) {
        return Some(exact);
    }
    // Fallback: match major-only cycle (e.g. `18.0` -> `18`).
    if let Some((major, _)) = cycle.split_once('.') {
        return cycles.iter().find(|c| c.cycle == major);
    }
    None
}

fn is_supported(cycle: &EolCycle, today: YmdDate, warn_days: i64) -> bool {
    match &cycle.eol {
        EolValue::Flag(false) => true,
        EolValue::Flag(true) => false,
        EolValue::Date(s) => YmdDate::parse(s).is_some_and(|d| d.days_since(today) > warn_days),
    }
}

/// Picks the best supported target version: prefers a supported cycle in the
/// same major version (to avoid unnecessary major jumps), otherwise picks the
/// newest supported cycle.
fn recommend_version(
    cycles: &[EolCycle],
    today: YmdDate,
    warn_days: i64,
    current_major: Option<u64>,
) -> Option<String> {
    let supported: Vec<&EolCycle> = cycles
        .iter()
        .filter(|c| is_supported(c, today, warn_days))
        .collect();
    if let Some(cur) = current_major
        && let Some(same_major) = supported
            .iter()
            .find(|c| major_number(&c.cycle) == Some(cur))
    {
        return Some(
            same_major
                .latest
                .clone()
                .unwrap_or_else(|| same_major.cycle.clone()),
        );
    }
    supported
        .first()
        .map(|c| c.latest.clone().unwrap_or_else(|| c.cycle.clone()))
}

/// Extracts the leading major version integer from strings like `"3.8"`,
/// `"v18.20.0"`, `"net6.0"`, or `"17"`.
pub fn major_number(version: &str) -> Option<u64> {
    let digits: String = version
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

/// Abstracts reading repository files from either a working tree or a bare git
/// clone.
trait RepoReader {
    fn read_text(&self, rel: &str) -> Option<String>;
    fn list_root_files(&self) -> Vec<String>;
}

struct FsReader<'a> {
    root: &'a Path,
}

impl RepoReader for FsReader<'_> {
    fn read_text(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(rel)).ok()
    }

    fn list_root_files(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(self.root) else {
            return vec![];
        };
        rd.filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect()
    }
}

struct GitTreeReader<'a> {
    repo: &'a Path,
    rev: &'a str,
}

impl RepoReader for GitTreeReader<'_> {
    fn read_text(&self, rel: &str) -> Option<String> {
        let spec = format!("{}:{rel}", self.rev);
        let out = Command::new("git")
            .arg("-C")
            .arg(self.repo)
            .args(["show", &spec])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn list_root_files(&self) -> Vec<String> {
        let Ok(out) = Command::new("git")
            .arg("-C")
            .arg(self.repo)
            .args(["ls-tree", "--name-only", self.rev])
            .output()
        else {
            return vec![];
        };
        if !out.status.success() {
            return vec![];
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    }
}

/// Detects runtime and framework versions in a working-tree directory `root`
/// for `language` (#707).
pub fn detect_components(root: &Path, language: Language) -> Vec<DetectedComponent> {
    detect_with(&FsReader { root }, language)
}

/// Detects runtime and framework versions from a git repository (working tree
/// or bare clone) at revision `rev` for `language` (#707).
pub fn detect_components_in_git(
    repo: &Path,
    rev: &str,
    language: Language,
) -> Vec<DetectedComponent> {
    detect_with(&GitTreeReader { repo, rev }, language)
}

fn detect_with(reader: &dyn RepoReader, language: Language) -> Vec<DetectedComponent> {
    let mut out = Vec::new();
    match language {
        Language::Rust => detect_rust(reader, &mut out),
        Language::Python => detect_python(reader, &mut out),
        Language::TypeScript => detect_typescript(reader, &mut out),
        Language::CSharp => detect_csharp(reader, &mut out),
        Language::Java => detect_java(reader, &mut out),
        Language::Go => detect_go(reader, &mut out),
        Language::Php => detect_php(reader, &mut out),
        Language::Kotlin => detect_kotlin(reader, &mut out),
        // Provider and chart versions are not runtimes with an EOL date.
        Language::OpenTofu | Language::Helm => {}
    }
    out
}

/// Normalizes a version string into a `major.minor` cycle (e.g. `1.75.0` -> `1.75`).
fn major_minor_cycle(raw: &str) -> Option<String> {
    let cleaned = extract_semver_prefix(raw)?;
    let mut parts = cleaned.split('.');
    let major = parts.next()?;
    let minor = parts.next().unwrap_or("0");
    Some(format!("{major}.{minor}"))
}

/// Normalizes a version string into a `major` cycle (e.g. `>=18.17.0` -> `18`).
fn major_cycle(raw: &str) -> Option<String> {
    let cleaned = extract_semver_prefix(raw)?;
    cleaned.split('.').next().map(ToOwned::to_owned)
}

/// Extracts the first `digits(.digits)*` run from a constraint string such as
/// `">=3.8,<3.12"`, `"^18.17.0"`, `"net6.0"`, or `"1.75.0"`.
fn extract_semver_prefix(raw: &str) -> Option<String> {
    let start = raw.find(|c: char| c.is_ascii_digit())?;
    let rest = &raw[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(rest.len());
    let candidate = rest[..end].trim_end_matches('.');
    (!candidate.is_empty()).then(|| candidate.to_owned())
}

fn detect_rust(reader: &dyn RepoReader, out: &mut Vec<DetectedComponent>) {
    if let Some(text) = reader.read_text("rust-toolchain.toml")
        && let Ok(val) = toml::from_str::<toml::Value>(&text)
        && let Some(ch) = val
            .get("toolchain")
            .and_then(|t| t.get("channel"))
            .and_then(toml::Value::as_str)
        && let Some(cycle) = major_minor_cycle(ch)
    {
        out.push(DetectedComponent {
            product: "rust".into(),
            kind: ComponentKind::Runtime,
            version: ch.to_owned(),
            cycle,
            source: "rust-toolchain.toml".into(),
            package: "rust".into(),
        });
        return;
    }
    if let Some(text) = reader.read_text("rust-toolchain") {
        let ch = text.trim();
        if let Some(cycle) = major_minor_cycle(ch) {
            out.push(DetectedComponent {
                product: "rust".into(),
                kind: ComponentKind::Runtime,
                version: ch.to_owned(),
                cycle,
                source: "rust-toolchain".into(),
                package: "rust".into(),
            });
            return;
        }
    }
    if let Some(text) = reader.read_text("Cargo.toml")
        && let Ok(val) = toml::from_str::<toml::Value>(&text)
        && let Some(msrv) = val
            .get("package")
            .and_then(|p| p.get("rust-version"))
            .and_then(toml::Value::as_str)
            .or_else(|| {
                val.get("workspace")
                    .and_then(|w| w.get("package"))
                    .and_then(|p| p.get("rust-version"))
                    .and_then(toml::Value::as_str)
            })
        && let Some(cycle) = major_minor_cycle(msrv)
    {
        out.push(DetectedComponent {
            product: "rust".into(),
            kind: ComponentKind::Runtime,
            version: msrv.to_owned(),
            cycle,
            source: "Cargo.toml".into(),
            package: "rust".into(),
        });
    }
}

fn detect_python(reader: &dyn RepoReader, out: &mut Vec<DetectedComponent>) {
    let mut found_runtime = false;
    if let Some(text) = reader.read_text(".python-version") {
        let ver = text.lines().next().unwrap_or("").trim();
        if let Some(cycle) = major_minor_cycle(ver) {
            out.push(DetectedComponent {
                product: "python".into(),
                kind: ComponentKind::Runtime,
                version: ver.to_owned(),
                cycle,
                source: ".python-version".into(),
                package: "python".into(),
            });
            found_runtime = true;
        }
    }
    if let Some(text) = reader.read_text("pyproject.toml")
        && let Ok(val) = toml::from_str::<toml::Value>(&text)
    {
        if !found_runtime
            && let Some(req) = val
                .get("project")
                .and_then(|p| p.get("requires-python"))
                .and_then(toml::Value::as_str)
            && let Some(cycle) = major_minor_cycle(req)
        {
            out.push(DetectedComponent {
                product: "python".into(),
                kind: ComponentKind::Runtime,
                version: req.to_owned(),
                cycle,
                source: "pyproject.toml".into(),
                package: "python".into(),
            });
        }
        if let Some(deps) = val
            .get("project")
            .and_then(|p| p.get("dependencies"))
            .and_then(toml::Value::as_array)
        {
            for dep in deps.iter().filter_map(toml::Value::as_str) {
                detect_python_framework_spec(dep, "pyproject.toml", out);
            }
        }
    }
    if let Some(text) = reader.read_text("requirements.txt") {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            detect_python_framework_spec(line, "requirements.txt", out);
        }
    }
}

fn detect_python_framework_spec(spec: &str, source: &str, out: &mut Vec<DetectedComponent>) {
    let lower = spec.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("django")
        .filter(|r| r.starts_with(['=', '>', '<', '~', ' ']))
        && let Some(cycle) = major_minor_cycle(rest)
        && !out.iter().any(|c| c.product == "django")
    {
        let ver = extract_semver_prefix(rest).unwrap_or_else(|| cycle.clone());
        out.push(DetectedComponent {
            product: "django".into(),
            kind: ComponentKind::Framework,
            version: ver,
            cycle,
            source: source.into(),
            package: "django".into(),
        });
    }
}

fn detect_typescript(reader: &dyn RepoReader, out: &mut Vec<DetectedComponent>) {
    let mut found_node = false;
    for file in [".nvmrc", ".node-version"] {
        if let Some(text) = reader.read_text(file) {
            let ver = text.lines().next().unwrap_or("").trim();
            if let Some(cycle) = major_cycle(ver) {
                out.push(DetectedComponent {
                    product: "nodejs".into(),
                    kind: ComponentKind::Runtime,
                    version: ver.to_owned(),
                    cycle,
                    source: file.into(),
                    package: "nodejs".into(),
                });
                found_node = true;
                break;
            }
        }
    }
    if let Some(text) = reader.read_text("package.json")
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
    {
        if !found_node
            && let Some(node) = val
                .get("engines")
                .and_then(|e| e.get("node"))
                .and_then(serde_json::Value::as_str)
            && let Some(cycle) = major_cycle(node)
        {
            out.push(DetectedComponent {
                product: "nodejs".into(),
                kind: ComponentKind::Runtime,
                version: node.to_owned(),
                cycle,
                source: "package.json".into(),
                package: "nodejs".into(),
            });
        }
        let dep_version = |name: &str| {
            val.get("dependencies")
                .and_then(|d| d.get(name))
                .or_else(|| val.get("devDependencies").and_then(|d| d.get(name)))
                .and_then(serde_json::Value::as_str)
        };
        if let Some(next_ver) = dep_version("next")
            && let Some(cycle) = major_cycle(next_ver)
        {
            out.push(DetectedComponent {
                product: "nextjs".into(),
                kind: ComponentKind::Framework,
                version: next_ver.to_owned(),
                cycle,
                source: "package.json".into(),
                package: "next".into(),
            });
        }
    }
}

fn detect_csharp(reader: &dyn RepoReader, out: &mut Vec<DetectedComponent>) {
    let mut candidates: Vec<String> = reader
        .list_root_files()
        .into_iter()
        .filter(|f| f.ends_with(".csproj") || f == "Directory.Build.props")
        .collect();
    candidates.sort();
    for file in candidates {
        let Some(text) = reader.read_text(&file) else {
            continue;
        };
        let Ok(doc) = roxmltree::Document::parse(&text) else {
            continue;
        };
        for node in doc.descendants() {
            if matches!(
                node.tag_name().name(),
                "TargetFramework" | "TargetFrameworks"
            ) && let Some(raw) = node.text()
            {
                for tfm in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(cycle) = dotnet_tfm_cycle(tfm) {
                        out.push(DetectedComponent {
                            product: "dotnet".into(),
                            kind: ComponentKind::Runtime,
                            version: tfm.to_owned(),
                            cycle,
                            source: file.clone(),
                            package: "dotnet".into(),
                        });
                        return;
                    }
                }
            }
        }
    }
    if let Some(text) = reader.read_text("global.json")
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(ver) = val
            .get("sdk")
            .and_then(|s| s.get("version"))
            .and_then(serde_json::Value::as_str)
        && let Some(cycle) = major_minor_cycle(ver)
    {
        out.push(DetectedComponent {
            product: "dotnet".into(),
            kind: ComponentKind::Runtime,
            version: ver.to_owned(),
            cycle,
            source: "global.json".into(),
            package: "dotnet".into(),
        });
    }
}

fn dotnet_tfm_cycle(tfm: &str) -> Option<String> {
    let lower = tfm.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("netcoreapp")
        .or_else(|| lower.strip_prefix("net"))?;
    major_minor_cycle(rest)
}

fn detect_java(reader: &dyn RepoReader, out: &mut Vec<DetectedComponent>) {
    let mut found_java = false;
    if let Some(text) = reader.read_text(".java-version") {
        let ver = text.lines().next().unwrap_or("").trim();
        if let Some(cycle) = java_cycle(ver) {
            out.push(DetectedComponent {
                product: "java".into(),
                kind: ComponentKind::Runtime,
                version: ver.to_owned(),
                cycle,
                source: ".java-version".into(),
                package: "java".into(),
            });
            found_java = true;
        }
    }
    if let Some(text) = reader.read_text("pom.xml")
        && let Ok(doc) = roxmltree::Document::parse(&text)
    {
        if !found_java {
            for tag in [
                "java.version",
                "maven.compiler.release",
                "maven.compiler.source",
            ] {
                if let Some(ver) = doc
                    .descendants()
                    .find(|n| n.tag_name().name() == tag)
                    .and_then(|n| n.text())
                    .map(str::trim)
                    && let Some(cycle) = java_cycle(ver)
                {
                    out.push(DetectedComponent {
                        product: "java".into(),
                        kind: ComponentKind::Runtime,
                        version: ver.to_owned(),
                        cycle,
                        source: "pom.xml".into(),
                        package: "java".into(),
                    });
                    found_java = true;
                    break;
                }
            }
        }
        // Detect Spring Boot parent POM version.
        if let Some(parent) = doc.descendants().find(|n| n.tag_name().name() == "parent") {
            let artifact = parent
                .children()
                .find(|n| n.tag_name().name() == "artifactId")
                .and_then(|n| n.text())
                .map(str::trim);
            let version = parent
                .children()
                .find(|n| n.tag_name().name() == "version")
                .and_then(|n| n.text())
                .map(str::trim);
            if artifact == Some("spring-boot-starter-parent")
                && let Some(ver) = version
                && let Some(cycle) = major_minor_cycle(ver)
            {
                out.push(DetectedComponent {
                    product: "spring-boot".into(),
                    kind: ComponentKind::Framework,
                    version: ver.to_owned(),
                    cycle,
                    source: "pom.xml".into(),
                    package: "org.springframework.boot:spring-boot-starter-parent".into(),
                });
            }
        }
    }
    if !found_java {
        for gradle in ["build.gradle.kts", "build.gradle"] {
            if let Some(text) = reader.read_text(gradle)
                && let Some(ver) = extract_gradle_java_version(&text)
                && let Some(cycle) = java_cycle(&ver)
            {
                out.push(DetectedComponent {
                    product: "java".into(),
                    kind: ComponentKind::Runtime,
                    version: ver,
                    cycle,
                    source: gradle.into(),
                    package: "java".into(),
                });
                break;
            }
        }
    }
}

fn java_cycle(raw: &str) -> Option<String> {
    let cleaned = extract_semver_prefix(raw)?;
    if let Some(rest) = cleaned.strip_prefix("1.") {
        return rest.split('.').next().map(ToOwned::to_owned);
    }
    cleaned.split('.').next().map(ToOwned::to_owned)
}

fn extract_gradle_java_version(text: &str) -> Option<String> {
    let re = Regex::new(
        r"(?:JavaLanguageVersion\.of\(\s*(\d+)\s*\)|sourceCompatibility\s*=\s*['\x22]?(?:JavaVersion\.VERSION_)?(\d+(?:_\d+)?)['\x22]?)",
    )
    .ok()?;
    let caps = re.captures(text)?;
    let raw = caps
        .get(1)
        .or_else(|| caps.get(2))?
        .as_str()
        .replace('_', ".");
    Some(raw)
}

fn detect_go(reader: &dyn RepoReader, out: &mut Vec<DetectedComponent>) {
    if let Some(text) = reader.read_text("go.mod") {
        for line in text.lines() {
            if let Some(rest) = line.trim().strip_prefix("go ")
                && let Some(cycle) = major_minor_cycle(rest)
            {
                out.push(DetectedComponent {
                    product: "go".into(),
                    kind: ComponentKind::Runtime,
                    version: rest.trim().to_owned(),
                    cycle,
                    source: "go.mod".into(),
                    package: "go".into(),
                });
                break;
            }
        }
    }
}

fn detect_php(reader: &dyn RepoReader, out: &mut Vec<DetectedComponent>) {
    if let Some(text) = reader.read_text("composer.json")
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(req) = val.get("require")
    {
        if let Some(php) = req.get("php").and_then(serde_json::Value::as_str)
            && let Some(cycle) = major_minor_cycle(php)
        {
            out.push(DetectedComponent {
                product: "php".into(),
                kind: ComponentKind::Runtime,
                version: php.to_owned(),
                cycle,
                source: "composer.json".into(),
                package: "php".into(),
            });
        }
        if let Some(laravel) = req
            .get("laravel/framework")
            .and_then(serde_json::Value::as_str)
            && let Some(cycle) = major_cycle(laravel)
        {
            out.push(DetectedComponent {
                product: "laravel".into(),
                kind: ComponentKind::Framework,
                version: laravel.to_owned(),
                cycle,
                source: "composer.json".into(),
                package: "laravel/framework".into(),
            });
        }
    }
}

fn detect_kotlin(reader: &dyn RepoReader, out: &mut Vec<DetectedComponent>) {
    let re =
        Regex::new(r#"kotlin\(["'][^"']+["']\)\s+version\s+["'](\d+\.\d+(?:\.\d+)?)["']"#).ok();
    for gradle in ["build.gradle.kts", "build.gradle"] {
        if let Some(text) = reader.read_text(gradle)
            && let Some(re) = &re
            && let Some(caps) = re.captures(&text)
        {
            let ver = caps[1].to_owned();
            if let Some(cycle) = major_minor_cycle(&ver) {
                out.push(DetectedComponent {
                    product: "kotlin".into(),
                    kind: ComponentKind::Runtime,
                    version: ver,
                    cycle,
                    source: gradle.into(),
                    package: "kotlin".into(),
                });
                break;
            }
        }
    }
    detect_java(reader, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemReader(BTreeMap<String, String>);

    impl RepoReader for MemReader {
        fn read_text(&self, rel: &str) -> Option<String> {
            self.0.get(rel).cloned()
        }

        fn list_root_files(&self) -> Vec<String> {
            self.0.keys().cloned().collect()
        }
    }

    fn reader(files: &[(&str, &str)]) -> MemReader {
        MemReader(
            files
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn date_arithmetic_handles_leap_years_and_round_trips() {
        let d1 = YmdDate::parse("2024-02-28").unwrap();
        let d2 = YmdDate::parse("2024-03-01").unwrap();
        assert_eq!(d2.days_since(d1), 2);
        let round = YmdDate::from_days_since_epoch(d2.days_since_epoch());
        assert_eq!(round, d2);
        assert_eq!(d2.to_string(), "2024-03-01");
    }

    #[test]
    fn detects_runtime_and_frameworks_across_profiles() {
        let py = detect_with(
            &reader(&[
                (".python-version", "3.8.20\n"),
                ("requirements.txt", "Django==3.2.25\nrequests==2.32.0\n"),
            ]),
            Language::Python,
        );
        assert_eq!(py.len(), 2);
        assert_eq!(py[0].product, "python");
        assert_eq!(py[0].cycle, "3.8");
        assert_eq!(py[1].product, "django");
        assert_eq!(py[1].cycle, "3.2");

        let ts = detect_with(
            &reader(&[(
                "package.json",
                r#"{"engines":{"node":">=18.17.0"},"dependencies":{"next":"13.5.6"}}"#,
            )]),
            Language::TypeScript,
        );
        assert_eq!(ts.len(), 2);
        assert_eq!(ts[0].product, "nodejs");
        assert_eq!(ts[0].cycle, "18");
        assert_eq!(ts[1].product, "nextjs");
        assert_eq!(ts[1].cycle, "13");

        let rust = detect_with(
            &reader(&[("rust-toolchain.toml", "[toolchain]\nchannel = \"1.70.0\"\n")]),
            Language::Rust,
        );
        assert_eq!(rust.len(), 1);
        assert_eq!(rust[0].product, "rust");
        assert_eq!(rust[0].cycle, "1.70");

        let cs = detect_with(
            &reader(&[(
                "App.csproj",
                "<Project><PropertyGroup><TargetFramework>net6.0</TargetFramework></PropertyGroup></Project>",
            )]),
            Language::CSharp,
        );
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].product, "dotnet");
        assert_eq!(cs[0].cycle, "6.0");

        let java = detect_with(
            &reader(&[(
                "pom.xml",
                "<project><parent><artifactId>spring-boot-starter-parent</artifactId><version>2.7.18</version></parent><properties><java.version>11</java.version></properties></project>",
            )]),
            Language::Java,
        );
        assert_eq!(java.len(), 2);
        assert_eq!(java[0].product, "java");
        assert_eq!(java[0].cycle, "11");
        assert_eq!(java[1].product, "spring-boot");
        assert_eq!(java[1].cycle, "2.7");
    }

    #[test]
    fn flags_expired_and_expiring_soon_and_requires_approval_for_major_runtime() {
        let catalog = EolCatalog::builtin();
        let today = YmdDate::parse("2026-09-01").unwrap();
        let components = vec![
            // Node 18 expired in 2025-04-30; upgrading to Node 24 is a major runtime upgrade.
            DetectedComponent {
                product: "nodejs".into(),
                kind: ComponentKind::Runtime,
                version: "18.20.8".into(),
                cycle: "18".into(),
                source: ".nvmrc".into(),
                package: "nodejs".into(),
            },
            // Python 3.10 expires 2026-10-31 (60 days left <= 90); upgrading to 3.13 is minor.
            DetectedComponent {
                product: "python".into(),
                kind: ComponentKind::Runtime,
                version: "3.10.16".into(),
                cycle: "3.10".into(),
                source: ".python-version".into(),
                package: "python".into(),
            },
            // Django 3.2 expired 2024-04-01; framework major upgrade does not trigger runtime major guard.
            DetectedComponent {
                product: "django".into(),
                kind: ComponentKind::Framework,
                version: "3.2.25".into(),
                cycle: "3.2".into(),
                source: "requirements.txt".into(),
                package: "django".into(),
            },
        ];
        let findings = check_eol(&components, &catalog, today, 90);
        assert_eq!(findings.len(), 3);

        // Node 18: expired + major runtime upgrade -> requires approval.
        assert!(matches!(findings[0].status, EolStatus::Expired { .. }));
        assert_eq!(findings[0].eol_date, "2025-04-30");
        assert!(findings[0].is_major_upgrade);
        assert!(findings[0].requires_approval());

        // Python 3.10: expiring in 60 days + same major (3.x) -> no major approval required.
        assert_eq!(
            findings[1].status,
            EolStatus::ExpiringSoon { days_left: 60 }
        );
        assert!(!findings[1].is_major_upgrade);
        assert!(!findings[1].requires_approval());

        // Django 3.2: expired framework -> major upgrade, not a runtime.
        assert!(matches!(findings[2].status, EolStatus::Expired { .. }));
        assert!(findings[2].is_major_upgrade);
        assert!(!findings[2].requires_approval());
    }

    #[test]
    fn parses_endoflife_date_product_array_json() {
        let mut catalog = EolCatalog::default();
        catalog
            .insert_product_json(
                "python",
                r#"[{"cycle":"3.8","eol":"2024-10-07","latest":"3.8.20","lts":false}]"#,
            )
            .unwrap();
        assert_eq!(catalog.products["python"][0].cycle, "3.8");
    }
}

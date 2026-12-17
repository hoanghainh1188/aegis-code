//! Runtime and framework End-of-Life (EOL) reporting and upgrade job creation
//! (#707).
//!
//! Scans registered repositories against a configurable `endoflife.date`-style
//! catalog (bundled offline baseline, local file/directory mirror, or HTTP
//! mirror URL), groups alerts by contract (tenant) and repository, and creates
//! CVE-lane upgrade jobs while enforcing explicit human approval before any
//! major runtime version upgrade.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use aegis_lang::{
    ComponentKind, DetectedComponent, EolCatalog, EolFinding, Language, YmdDate, check_eol,
    detect_components, detect_components_in_git,
};
use aegis_lifecycle::Modes;
use aegis_store::{NewJob, Page, Repo, RepoId, Store, StoreError, TenantId};
use serde::{Deserialize, Serialize};

use crate::api::{CreateCveJob, cve_job};

/// Default EOL warning lead time in days.
pub const DEFAULT_WARN_DAYS: u32 = 90;

/// How long an HTTP-fetched `endoflife.date` product response is cached in memory.
const HTTP_CACHE_TTL: Duration = Duration::from_secs(3600);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// `[eol]` section of `server.toml` (#707).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EolSection {
    /// Optional EOL data source:
    /// - `None`: built-in offline catalog baseline
    /// - local JSON file path (product map `{ "python": [...] }`)
    /// - local directory containing `<product>.json` files
    /// - HTTP(S) base URL compatible with `endoflife.date` (e.g.
    ///   `https://endoflife.date/api` or an internal on-premise mirror)
    #[serde(default)]
    pub source: Option<String>,
    /// Flag components reaching EOL within this many days.
    #[serde(default = "default_warn_days")]
    pub warn_days: u32,
}

fn default_warn_days() -> u32 {
    DEFAULT_WARN_DAYS
}

impl Default for EolSection {
    fn default() -> Self {
        Self {
            source: None,
            warn_days: DEFAULT_WARN_DAYS,
        }
    }
}

/// One repository's EOL findings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoEol {
    pub repo_id: i64,
    pub repo_slug: String,
    pub language: String,
    pub findings: Vec<EolFinding>,
}

/// EOL findings grouped under one contract (tenant).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractEol {
    pub tenant: String,
    pub repos: Vec<RepoEol>,
}

/// Full EOL compliance report grouped by contract and repository (#707).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EolReport {
    pub warn_days: u32,
    pub generated_on: String,
    pub contracts: Vec<ContractEol>,
}

impl EolReport {
    pub fn total_findings(&self) -> usize {
        self.contracts
            .iter()
            .flat_map(|c| &c.repos)
            .map(|r| r.findings.len())
            .sum()
    }
}

/// Request to queue a CVE-lane upgrade job for an EOL finding (#707).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EolUpgradeRequest {
    pub product: String,
    pub cycle: String,
    pub package: String,
    pub version: String,
    pub kind: ComponentKind,
    #[serde(default)]
    pub is_major: bool,
    /// Must be `true` when `kind == ComponentKind::Runtime && is_major`.
    /// An approved major upgrade runs as an `upgrade` job (#809).
    #[serde(default)]
    pub approve_major: bool,
    /// The repo's approved recipe an approved major upgrade runs first
    /// (#809), by its name in the repo's `upgrade_recipes`.
    #[serde(default)]
    pub recipe: Option<String>,
}

impl EolUpgradeRequest {
    /// Whether it runs as an `upgrade` job (#809): a major upgrade a
    /// maintainer approved. Anything else is a CVE-lane raise.
    pub fn is_approved_major(&self) -> bool {
        self.is_major && self.approve_major
    }
}

/// Why an EOL upgrade job was not queued.
#[derive(Debug)]
pub enum EolJobError {
    /// The request, or the repo's recipes, refuse it: the reason.
    Refused(String),
    Store(StoreError),
}

impl From<StoreError> for EolJobError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// The job an EOL upgrade request queues on `repo_id` (#707, #809). An
/// approved major upgrade reads the repo's approved recipes from its
/// configuration, as its worker will: without `modes`, or with no recipe
/// by the name it gives, it is refused rather than queued as a bug fix.
pub async fn eol_upgrade_job(
    store: &Store,
    modes: Option<&Modes>,
    repo_id: RepoId,
    req: &EolUpgradeRequest,
) -> Result<NewJob, EolJobError> {
    let recipes = if req.is_approved_major() {
        let modes = modes.ok_or_else(|| {
            EolJobError::Refused(
                "this server has no repo configuration to read the repo's upgrade recipes from"
                    .into(),
            )
        })?;
        let repo = store
            .repo(repo_id)
            .await?
            .ok_or_else(|| EolJobError::Refused(format!("no repo with id {}", repo_id.0)))?;
        modes
            .run_config(&repo)
            .map_err(|e| EolJobError::Refused(e.to_string()))?
            .repo
            .upgrade_recipes
    } else {
        Vec::new()
    };
    build_eol_upgrade_job(repo_id, req, &recipes).map_err(EolJobError::Refused)
}

/// Validates an EOL upgrade request and builds its [`NewJob`] (#707):
/// refuses unapproved major runtime upgrades. An approved major upgrade is
/// an `upgrade` job running the recipe it names of `recipes`, the repo's
/// approved ones (#809); anything else is a CVE-lane raise.
pub fn build_eol_upgrade_job(
    repo_id: RepoId,
    req: &EolUpgradeRequest,
    recipes: &[aegis_lifecycle::UpgradeRecipe],
) -> Result<NewJob, String> {
    if req.kind == ComponentKind::Runtime && req.is_major && !req.approve_major {
        return Err(format!(
            "upgrading runtime `{}` across a major version to `{}` requires explicit approval",
            req.product, req.version
        ));
    }
    if req.is_approved_major() {
        let recipe = crate::upgrade_job::approved_recipe(recipes, req.recipe.as_deref())?;
        return crate::upgrade_job::upgrade_job(
            repo_id,
            &crate::upgrade_job::UpgradeTarget {
                recipe: recipe.name.clone(),
                product: req.product.trim().to_owned(),
                cycle: req.cycle.trim().to_owned(),
                version: req.version.trim().to_owned(),
                campaign: None,
            },
        );
    }
    let advisory = format!(
        "EOL-{}-{}",
        sanitize_advisory_part(&req.product),
        sanitize_advisory_part(&req.cycle)
    );
    cve_job(
        repo_id,
        &CreateCveJob {
            package: req.package.clone(),
            version: req.version.clone(),
            advisory,
        },
    )
}

fn sanitize_advisory_part(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "unknown".into()
    } else {
        cleaned
    }
}

#[derive(Default)]
struct HttpCache {
    fetched: HashMap<String, (Instant, String)>,
}

/// Loads EOL catalogs and scans visible repositories.
#[derive(Clone)]
pub struct EolService {
    config: EolSection,
    cache: Arc<Mutex<HttpCache>>,
}

impl Default for EolService {
    fn default() -> Self {
        Self::new(EolSection::default())
    }
}

impl EolService {
    pub fn new(config: EolSection) -> Self {
        Self {
            config,
            cache: Arc::new(Mutex::new(HttpCache::default())),
        }
    }

    pub fn config(&self) -> &EolSection {
        &self.config
    }

    /// Scans all visible repositories and builds an [`EolReport`] grouped by
    /// contract (tenant) and repo.
    pub async fn report(
        &self,
        store: &Store,
        modes: &Modes,
        visible: Option<&[RepoId]>,
    ) -> Result<EolReport, StoreError> {
        self.report_on(store, modes, visible, YmdDate::today_utc())
            .await
    }

    /// Deterministic variant of [`Self::report`] pinned to `today` for tests.
    pub async fn report_on(
        &self,
        store: &Store,
        modes: &Modes,
        visible: Option<&[RepoId]>,
        today: YmdDate,
    ) -> Result<EolReport, StoreError> {
        let tenants: HashMap<TenantId, String> = store
            .tenants()
            .await?
            .into_iter()
            .map(|t| (t.id, t.slug))
            .collect();
        let repos = list_all_repos(store).await?;
        let visible_set: Option<BTreeSet<RepoId>> =
            visible.map(|ids| ids.iter().copied().collect());

        // First collect detected components per visible repo.
        let mut scanned: Vec<(String, Repo, Vec<DetectedComponent>)> = Vec::new();
        let mut products_needed: BTreeSet<String> = BTreeSet::new();
        for repo in repos {
            if let Some(set) = &visible_set
                && !set.contains(&repo.id)
            {
                continue;
            }
            let run_cfg = match modes.run_config(&repo) {
                Ok(run_cfg) => run_cfg,
                Err(e) => {
                    tracing::warn!(repo = %repo.slug, error = %e, "EOL scan skips the repo: its settings do not read");
                    continue;
                }
            };
            let path = run_cfg.repo.path;
            if !path.exists() {
                tracing::debug!(repo = %repo.slug, path = %path.display(), "EOL scan skips the repo: not cloned yet");
                continue;
            }
            let lang = run_cfg.repo.language;
            let branch = repo.default_branch.clone();
            let comps = match tokio::task::spawn_blocking(move || {
                scan_repo_path(&path, &branch, lang)
            })
            .await
            {
                Ok(comps) => comps,
                Err(e) => {
                    tracing::warn!(repo = %repo.slug, error = %e, "EOL scan of the repo failed; it is left out of the report");
                    continue;
                }
            };
            for c in &comps {
                products_needed.insert(c.product.to_ascii_lowercase());
            }
            let tenant = tenants
                .get(&repo.tenant_id)
                .cloned()
                .unwrap_or_else(|| format!("tenant-{}", repo.tenant_id.0));
            scanned.push((tenant, repo, comps));
        }

        let catalog = self.load_catalog(&products_needed).await;
        let warn_days = i64::from(self.config.warn_days);
        let mut by_tenant: BTreeMap<String, Vec<RepoEol>> = BTreeMap::new();
        for (tenant, repo, comps) in scanned {
            let findings = check_eol(&comps, &catalog, today, warn_days);
            if findings.is_empty() {
                continue;
            }
            by_tenant.entry(tenant).or_default().push(RepoEol {
                repo_id: repo.id.0,
                repo_slug: repo.slug,
                language: repo.language,
                findings,
            });
        }
        let contracts = by_tenant
            .into_iter()
            .map(|(tenant, mut repos)| {
                repos.sort_by(|a, b| a.repo_slug.cmp(&b.repo_slug));
                ContractEol { tenant, repos }
            })
            .collect();
        Ok(EolReport {
            warn_days: self.config.warn_days,
            generated_on: today.to_string(),
            contracts,
        })
    }

    async fn load_catalog(&self, products: &BTreeSet<String>) -> EolCatalog {
        let mut catalog = EolCatalog::builtin();
        let Some(source) = self.config.source.as_deref() else {
            return catalog;
        };
        let source = source.trim();
        if source.starts_with("http://") || source.starts_with("https://") {
            let base = source.trim_end_matches('/');
            let client = match reqwest::Client::builder().timeout(HTTP_TIMEOUT).build() {
                Ok(client) => Some(client),
                Err(e) => {
                    tracing::warn!(error = %e, "no HTTP client for the EOL source; only cached and built-in data are used");
                    None
                }
            };
            for product in products {
                if let Some(body) = self.fetch_product(client.as_ref(), base, product).await
                    && let Err(e) = catalog.insert_product_json(product, &body)
                {
                    tracing::warn!(product, error = %e, "ignoring invalid EOL payload from source");
                }
            }
            return catalog;
        }
        let path = Path::new(source);
        if tokio::fs::metadata(path).await.is_ok_and(|m| m.is_dir()) {
            for product in products {
                let file = path.join(format!("{product}.json"));
                match tokio::fs::read_to_string(&file).await {
                    Ok(body) => {
                        if let Err(e) = catalog.insert_product_json(product, &body) {
                            tracing::warn!(file = %file.display(), error = %e, "ignoring invalid EOL file");
                        }
                    }
                    // A product the source has no file for: the built-in data.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        tracing::warn!(file = %file.display(), error = %e, "EOL file does not read; using the built-in data");
                    }
                }
            }
            return catalog;
        }
        match tokio::fs::read_to_string(path).await {
            Ok(body) => match EolCatalog::from_json(&body) {
                Ok(override_cat) => catalog.merge(override_cat),
                Err(e) => {
                    tracing::warn!(file = %path.display(), error = %e, "ignoring invalid EOL catalog file");
                }
            },
            Err(e) => {
                tracing::warn!(file = %path.display(), error = %e, "EOL source does not read; using the built-in catalog");
            }
        }
        catalog
    }

    async fn fetch_product(
        &self,
        client: Option<&reqwest::Client>,
        base: &str,
        product: &str,
    ) -> Option<String> {
        {
            let guard = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((at, body)) = guard.fetched.get(product)
                && at.elapsed() < HTTP_CACHE_TTL
            {
                return Some(body.clone());
            }
        }
        let client = client?;
        let url = format!("{base}/{product}.json");
        let resp = match client.get(&url).send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                tracing::warn!(url, status = %r.status(), "EOL source answered with an error; using the built-in data");
                return None;
            }
            Err(e) => {
                tracing::warn!(url, error = %e, "EOL source fetch failed; using the built-in data");
                return None;
            }
        };
        let body = match resp.text().await {
            Ok(body) => body,
            Err(e) => {
                tracing::warn!(url, error = %e, "EOL source answer does not read; using the built-in data");
                return None;
            }
        };
        let mut guard = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .fetched
            .insert(product.to_owned(), (Instant::now(), body.clone()));
        Some(body)
    }
}

/// Reads detected components from a repository path, handling both bare git
/// clones (as created by `aegis-lifecycle::clone`) and regular working trees.
fn scan_repo_path(path: &Path, default_branch: &str, language: Language) -> Vec<DetectedComponent> {
    if path.join("HEAD").is_file() && !path.join(".git").exists() {
        let comps = detect_components_in_git(path, default_branch, language);
        if !comps.is_empty() {
            return comps;
        }
        return detect_components_in_git(path, "HEAD", language);
    }
    let comps = detect_components(path, language);
    if !comps.is_empty() {
        return comps;
    }
    detect_components_in_git(path, default_branch, language)
}

async fn list_all_repos(store: &Store) -> Result<Vec<Repo>, StoreError> {
    const LIMIT: u32 = 200;
    let mut out = Vec::new();
    let mut page = Page::first(LIMIT);
    loop {
        let batch = store.list_repos(page).await?;
        let count = batch.items.len();
        let last = batch.items.last().map(|r| r.id.0);
        out.extend(batch.items);
        if count < LIMIT as usize {
            break;
        }
        let Some(after) = last else {
            break;
        };
        page = Page::after(after, LIMIT);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_runtime_upgrade_requires_explicit_approval() {
        let req = EolUpgradeRequest {
            product: "nodejs".into(),
            cycle: "18".into(),
            package: "nodejs".into(),
            version: "24.0.0".into(),
            kind: ComponentKind::Runtime,
            is_major: true,
            approve_major: false,
            recipe: Some("node-24".into()),
        };
        let err = build_eol_upgrade_job(RepoId(1), &req, &[recipe("node-24")]).unwrap_err();
        assert!(err.contains("requires explicit approval"), "{err}");

        let approved = EolUpgradeRequest {
            approve_major: true,
            ..req
        };
        let job = build_eol_upgrade_job(RepoId(1), &approved, &[recipe("node-24")]).unwrap();
        assert_eq!(job.source, aegis_store::JobSource::Upgrade);
        assert_eq!(job.issue_ref, "upgrade:node-24 nodejs 18 24.0.0");
    }

    fn recipe(name: &str) -> aegis_lifecycle::UpgradeRecipe {
        aegis_lifecycle::UpgradeRecipe {
            name: name.into(),
            version: "1".into(),
            bumps: vec![],
            command: vec!["true".into()],
        }
    }

    #[test]
    fn an_approved_major_upgrade_without_a_matching_recipe_is_refused() {
        let boot = EolUpgradeRequest {
            product: "spring-boot".into(),
            cycle: "2.7".into(),
            package: "org.springframework.boot:spring-boot".into(),
            version: "3.4.1".into(),
            kind: ComponentKind::Framework,
            is_major: true,
            approve_major: true,
            recipe: Some("boot-3".into()),
        };
        let none = build_eol_upgrade_job(RepoId(3), &boot, &[]).unwrap_err();
        assert!(none.contains("no upgrade recipe is approved"), "{none}");
        let other = build_eol_upgrade_job(RepoId(3), &boot, &[recipe("java-21")]).unwrap_err();
        assert!(other.contains("no upgrade recipe `boot-3`"), "{other}");
        let job = build_eol_upgrade_job(RepoId(3), &boot, &[recipe("boot-3")]).unwrap();
        assert_eq!(job.source, aegis_store::JobSource::Upgrade);
        assert_eq!(job.issue_ref, "upgrade:boot-3 spring-boot 2.7 3.4.1");
    }

    #[test]
    fn minor_runtime_and_framework_upgrades_do_not_require_major_approval() {
        let py = EolUpgradeRequest {
            product: "python".into(),
            cycle: "3.8".into(),
            package: "python".into(),
            version: "3.13.3".into(),
            kind: ComponentKind::Runtime,
            is_major: false,
            approve_major: false,
            recipe: None,
        };
        let job = build_eol_upgrade_job(RepoId(2), &py, &[]).unwrap();
        assert_eq!(job.issue_ref, "cve:EOL-python-3.8 python 3.13.3");

        let django = EolUpgradeRequest {
            product: "django".into(),
            cycle: "3.2".into(),
            package: "django".into(),
            version: "5.2.0".into(),
            kind: ComponentKind::Framework,
            is_major: true,
            approve_major: false,
            recipe: None,
        };
        let job = build_eol_upgrade_job(RepoId(2), &django, &[]).unwrap();
        assert_eq!(job.issue_ref, "cve:EOL-django-3.2 django 5.2.0");
    }
}

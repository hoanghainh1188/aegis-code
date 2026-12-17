//! #707: runtime & framework EOL detection, contract/repo reporting on the
//! dashboard and API, major-runtime upgrade approval guard, and one-click
//! CVE-lane upgrade job creation.

use crate::common;

use std::path::{Path, PathBuf};
use std::process::Command;

use aegis_lang::{
    ComponentKind, EolCatalog, EolStatus, Language, YmdDate, check_eol, detect_components_in_git,
};
use aegis_lifecycle::{CveTarget, ModeConfig, Modes};
use aegis_secrets::Secrets;
use aegis_server::api::router_with;
use aegis_server::eol::{EolSection, EolUpgradeRequest, build_eol_upgrade_job};
use aegis_server::web::RepoAdmin;
use aegis_store::testing::test_db;
use aegis_store::{JobSource, ModeName, NewRepo, RepoId, RepoRole};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const POC: &str = include_str!("../../../config/poc.toml");

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!("aegis-eol-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-C"])
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// Creates a bare git clone containing an EOL runtime and framework.
fn bare_fixture_repo(root: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let work = root.join(format!("{name}-work"));
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    for (rel, content) in files {
        let p = work.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, content).unwrap();
    }
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-qm", "fixture"]);

    let bare = root.join(format!("{name}.git"));
    let out = Command::new("git")
        .args(["clone", "--bare", "-q"])
        .arg(&work)
        .arg(&bare)
        .output()
        .unwrap();
    assert!(out.status.success(), "bare clone: {out:?}");
    bare
}

fn modes(state_dir: &Path) -> Modes {
    let mut cfg = ModeConfig::from_toml(POC).unwrap();
    cfg.run.state_dir = state_dir.join("state");
    Modes::new(Some(cfg), None).unwrap()
}

async fn api(
    app: &Router,
    token: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Pure fixture test (runs even without PostgreSQL): detects an EOL runtime
/// and framework from a bare clone, reports the exact EOL date from a local
/// mirror catalog, enforces major-runtime approval, and builds a valid CVE
/// upgrade job with the exact `package` and target `version`.
#[test]
fn bare_fixture_repo_reports_eol_runtime_and_builds_cve_upgrade_job() {
    let tmp = scratch("bare");
    let bare = bare_fixture_repo(
        &tmp.0,
        "legacy-py",
        &[
            (".python-version", "3.8.20\n"),
            ("requirements.txt", "Django==3.2.25\n"),
        ],
    );
    let comps = detect_components_in_git(&bare, "main", Language::Python);
    assert_eq!(comps.len(), 2, "{comps:?}");

    let catalog = EolCatalog::builtin();
    let today = YmdDate::parse("2026-09-01").unwrap();
    let findings = check_eol(&comps, &catalog, today, 90);
    assert_eq!(findings.len(), 2, "{findings:?}");

    let py = findings
        .iter()
        .find(|f| f.component.product == "python")
        .expect("python 3.8 finding");
    assert_eq!(py.eol_date, "2024-10-07");
    assert!(matches!(py.status, EolStatus::Expired { .. }));
    assert_eq!(py.recommended_version.as_deref(), Some("3.13.3"));
    assert!(!py.requires_approval());

    let job = build_eol_upgrade_job(
        RepoId(42),
        &EolUpgradeRequest {
            product: py.component.product.clone(),
            cycle: py.component.cycle.clone(),
            package: py.component.package.clone(),
            version: py.recommended_version.clone().unwrap(),
            kind: py.component.kind,
            is_major: py.is_major_upgrade,
            approve_major: false,
            recipe: None,
        },
        &[],
    )
    .unwrap();
    assert_eq!(job.source, JobSource::Cve);
    let target = CveTarget::from_ref(&job.issue_ref).unwrap();
    assert_eq!(target.package, "python");
    assert_eq!(target.version, "3.13.3");
    assert_eq!(target.advisory, "EOL-python-3.8");

    // Node 18 -> 24 crosses a major runtime version and must require approval.
    let node_bare = bare_fixture_repo(
        &tmp.0,
        "legacy-node",
        &[("package.json", r#"{"engines":{"node":">=18.20.0"}}"#)],
    );
    let node_comps = detect_components_in_git(&node_bare, "main", Language::TypeScript);
    let node_findings = check_eol(&node_comps, &catalog, today, 90);
    assert_eq!(node_findings.len(), 1);
    let node = &node_findings[0];
    assert_eq!(node.eol_date, "2025-04-30");
    assert!(node.requires_approval());
    assert!(
        build_eol_upgrade_job(
            RepoId(43),
            &EolUpgradeRequest {
                product: node.component.product.clone(),
                cycle: node.component.cycle.clone(),
                package: node.component.package.clone(),
                version: node.recommended_version.clone().unwrap(),
                kind: ComponentKind::Runtime,
                is_major: true,
                approve_major: false,
                recipe: None,
            },
            &[],
        )
        .is_err()
    );
}

/// Full server + dashboard + API integration test (runs when PostgreSQL is
/// configured via `AEGIS_TEST_DATABASE_URL`).
#[tokio::test]
async fn eol_report_lists_fixture_repo_and_one_click_creates_cve_upgrade_job() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let tmp = scratch("server");

    // Local on-premise mirror JSON catalog file.
    let mirror_file = tmp.0.join("eol-mirror.json");
    std::fs::write(
        &mirror_file,
        r#"{
          "nodejs": [
            {"cycle": "22", "eol": "2029-04-30", "latest": "22.14.0", "lts": true},
            {"cycle": "18", "eol": "2025-04-30", "latest": "18.20.8", "lts": true}
          ],
          "nextjs": [
            {"cycle": "15", "eol": "2029-10-31", "latest": "15.2.4"},
            {"cycle": "13", "eol": "2024-10-25", "latest": "13.5.6"}
          ]
        }"#,
    )
    .unwrap();

    // Register a TypeScript repo and place its bare clone at `<state_dir>/repos/<slug>`.
    let m = modes(&tmp.0);
    let repo = s
        .create_repo(&NewRepo {
            slug: "acme-web".into(),
            url: "https://example.com/acme/web.git".into(),
            default_branch: "main".into(),
            language: "typescript".into(),
            mode: ModeName::POC,
            max_concurrent_jobs: 1,
            config: json!({
                "sonar": null,
                "fork": {
                    "owner": "acme",
                    "name": "web",
                    "token_env": "AEGIS_TEST_FORK_TOKEN",
                },
                "upgrade_recipes": [{
                    "name": "node-22",
                    "version": "2026.12",
                    "command": ["npx", "npm-check-updates", "-u"],
                }],
            }),
        })
        .await
        .unwrap();
    let run_config = m.run_config(&repo).unwrap();
    // The worker reads the repo's approved recipes from its settings (#809).
    assert_eq!(run_config.repo.upgrade_recipes.len(), 1);
    assert_eq!(run_config.repo.upgrade_recipes[0].name, "node-22");
    let expected_clone = run_config.repo.path;
    let bare = bare_fixture_repo(
        &tmp.0,
        "acme-web-src",
        &[(
            "package.json",
            r#"{"engines":{"node":"18.20.8"},"dependencies":{"next":"13.5.6"}}"#,
        )],
    );
    std::fs::create_dir_all(expected_clone.parent().unwrap()).unwrap();
    std::fs::rename(&bare, &expected_clone).unwrap();

    let admin = RepoAdmin::new(m, Secrets::none()).with_eol(EolSection {
        source: Some(mirror_file.display().to_string()),
        warn_days: 90,
    });
    let app = router_with(s.clone(), common::auth(s), Some(admin));
    let maintainer = common::token(s, "mai").await;
    common::grant(s, "mai", repo.id, RepoRole::Maintainer).await;

    // 1. API report lists the EOL runtime & framework with their EOL dates.
    let (status, body) = api(&app, &maintainer, "GET", "/api/v1/reports/eol", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let findings = body["data"]["contracts"][0]["repos"][0]["findings"]
        .as_array()
        .expect("findings array");
    assert_eq!(findings.len(), 2, "{body}");
    assert!(
        findings
            .iter()
            .any(|f| f["component"]["product"] == "nodejs" && f["eol_date"] == "2025-04-30"),
        "{body}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f["component"]["product"] == "nextjs" && f["eol_date"] == "2024-10-25"),
        "{body}"
    );

    // 2. Unapproved major runtime upgrade is refused with 422.
    let (status, _) = api(
        &app,
        &maintainer,
        "POST",
        &format!("/api/v1/repos/{}/eol-upgrade", repo.id.0),
        Some(json!({
            "product": "nodejs",
            "cycle": "18",
            "package": "nodejs",
            "version": "22.14.0",
            "kind": "runtime",
            "is_major": true,
            "approve_major": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // 3. Framework upgrade (one-click API call) creates a CVE job with exact package & version.
    let (status, created) = api(
        &app,
        &maintainer,
        "POST",
        &format!("/api/v1/repos/{}/eol-upgrade", repo.id.0),
        Some(json!({
            "product": "nextjs",
            "cycle": "13",
            "package": "next",
            "version": "15.2.4",
            "kind": "framework",
            "is_major": true,
            "approve_major": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["data"]["source"], "cve");
    assert_eq!(
        created["data"]["issue_ref"],
        "cve:EOL-nextjs-13 next 15.2.4"
    );

    // 4. An approved major upgrade runs one of the repo's approved
    // recipes (#809): none named, or one it does not have, is refused
    // rather than queued as a bug fix.
    let approve = |recipe: Option<&str>| {
        json!({
            "product": "nodejs",
            "cycle": "18",
            "package": "nodejs",
            "version": "22.14.0",
            "kind": "runtime",
            "is_major": true,
            "approve_major": true,
            "recipe": recipe,
        })
    };
    let path = format!("/api/v1/repos/{}/eol-upgrade", repo.id.0);
    for (recipe, says) in [
        (None, "needs the recipe to run: one of `node-22`"),
        (Some("node-24"), "no upgrade recipe `node-24` is approved"),
    ] {
        let (status, refused) = api(&app, &maintainer, "POST", &path, Some(approve(recipe))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert!(refused.to_string().contains(says), "{refused}");
    }

    // 5. With its recipe it is an `upgrade` job.
    let (status, created_rt) = api(
        &app,
        &maintainer,
        "POST",
        &path,
        Some(approve(Some("node-22"))),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created_rt}");
    assert_eq!(created_rt["data"]["source"], "upgrade");
    assert_eq!(
        created_rt["data"]["issue_ref"],
        "upgrade:node-22 nodejs 18 22.14.0"
    );

    // Its worker runs the recipe before the agent: the issue names it.
    let id = aegis_store::JobId(created_rt["data"]["id"].as_i64().unwrap());
    let job = s.job(id).await.unwrap().unwrap();
    let issue = aegis_server::upgrade_job::upgrade_issue(&job).unwrap();
    assert_eq!(issue.upgrade.as_deref(), Some("node-22"));
    assert_eq!(issue.source.as_deref(), Some("upgrade"));
    assert!(issue.cve.is_none());
    assert_eq!(issue.id, job.ledger_key.as_str());
}

/// A repo with no approved recipe gets a refusal, not a job, when a major
/// upgrade is approved (#809).
#[tokio::test]
async fn an_approved_major_upgrade_on_a_repo_without_recipes_is_refused() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let tmp = scratch("no-recipes");
    let repo = s
        .create_repo(&NewRepo {
            slug: "acme-api".into(),
            url: "https://example.com/acme/api.git".into(),
            default_branch: "main".into(),
            language: "typescript".into(),
            mode: ModeName::POC,
            max_concurrent_jobs: 1,
            config: json!({
                "sonar": null,
                "fork": {
                    "owner": "acme",
                    "name": "api",
                    "token_env": "AEGIS_TEST_FORK_TOKEN",
                },
            }),
        })
        .await
        .unwrap();
    let admin = RepoAdmin::new(modes(&tmp.0), Secrets::none());
    let app = router_with(s.clone(), common::auth(s), Some(admin));
    let maintainer = common::token(s, "mai").await;
    common::grant(s, "mai", repo.id, RepoRole::Maintainer).await;

    let (status, refused) = api(
        &app,
        &maintainer,
        "POST",
        &format!("/api/v1/repos/{}/eol-upgrade", repo.id.0),
        Some(json!({
            "product": "nodejs",
            "cycle": "18",
            "package": "nodejs",
            "version": "22.14.0",
            "kind": "runtime",
            "is_major": true,
            "approve_major": true,
            "recipe": "node-22",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(
        refused
            .to_string()
            .contains("no upgrade recipe is approved for this repo"),
        "{refused}"
    );
    let jobs = s
        .list_jobs(
            &aegis_store::JobFilter::default(),
            aegis_store::Page::first(10),
        )
        .await
        .unwrap();
    assert!(jobs.items.is_empty(), "{:?}", jobs.items);
}

/// What the log got while the returned guard lived, on this thread.
#[derive(Clone, Default)]
struct Logged(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logged {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logged {
    fn start(&self) -> tracing::subscriber::DefaultGuard {
        let out = self.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || out.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::set_default(subscriber)
    }

    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// #878: a source that does not read and a repo whose settings do not
/// read still give a report, from the built-in catalog and without that
/// repo, but neither is passed over without a warning.
#[tokio::test]
async fn a_broken_eol_source_or_repo_is_warned_about_not_silently_skipped() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let tmp = scratch("warned");
    s.create_repo(&NewRepo {
        slug: "broken-settings".into(),
        url: "https://example.com/acme/broken.git".into(),
        default_branch: "main".into(),
        language: "typescript".into(),
        mode: ModeName::POC,
        max_concurrent_jobs: 1,
        config: json!({ "not_a_setting": 1 }),
    })
    .await
    .unwrap();
    let service = aegis_server::eol::EolService::new(EolSection {
        source: Some(tmp.0.join("missing-catalog.json").display().to_string()),
        warn_days: 180,
    });

    let log = Logged::default();
    let report = {
        let _guard = log.start();
        service
            .report_on(
                s,
                &modes(&tmp.0),
                None,
                YmdDate::parse("2026-12-17").unwrap(),
            )
            .await
            .unwrap()
    };
    assert!(report.contracts.is_empty(), "{report:?}");
    let log = log.text();
    assert!(
        log.contains("broken-settings") && log.contains("EOL scan skips the repo"),
        "{log}"
    );
    assert!(
        log.contains("missing-catalog.json") && log.contains("EOL source does not read"),
        "{log}"
    );
    db.drop().await;
}

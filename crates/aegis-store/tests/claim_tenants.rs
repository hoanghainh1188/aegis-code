//! #830: claims lock one tenant at a time, not the whole instance. Claims
//! for different tenants run side by side; a claim skips a tenant being
//! claimed from, and waits for it only when no other tenant has work. The
//! limits hold however many workers claim at once: `max_workers`, each
//! repo's and each tenant's `max_concurrent_jobs`.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use aegis_ledger::IssueId;
use aegis_store::testing::test_db;
use aegis_store::{
    Actor, Claim, Job, JobSource, ModeName, NewJob, NewRepo, RepoId, Store, TenantId,
};
use tokio::task::JoinSet;

const LEASE: Duration = Duration::from_secs(60);
const ANY: u32 = 10;
/// Longer than any claim takes when it does not wait.
const SETTLE: Duration = Duration::from_millis(300);

async fn tenant(s: &Store, slug: &str, cap: Option<u32>) -> TenantId {
    let id = s
        .create_tenant_by(slug, slug, &Actor::cli())
        .await
        .unwrap()
        .id;
    if cap.is_some() {
        s.set_tenant_limits_by(id, None, cap, &Actor::cli())
            .await
            .unwrap();
    }
    id
}

async fn repo_in(s: &Store, slug: &str, tenant: TenantId, max: u32) -> RepoId {
    let repo = NewRepo {
        slug: slug.into(),
        url: format!("https://github.com/example/{slug}"),
        default_branch: "main".into(),
        language: "rust".into(),
        mode: ModeName::POC,
        max_concurrent_jobs: max,
        config: serde_json::json!({}),
    };
    s.create_repo_in_by(&repo, tenant, &Actor::cli())
        .await
        .unwrap()
        .id
}

async fn job(s: &Store, repo: RepoId, n: u32) -> Job {
    s.create_job(&NewJob {
        repo_id: repo,
        issue_ref: format!("example/r{}#{n}", repo.0),
        ledger_key: IssueId::parse(format!("r{}-{n}", repo.0)).unwrap(),
        source: JobSource::Github,
        priority: None,
        sla_deadline: None,
    })
    .await
    .unwrap()
}

/// `claims` concurrent claims, by `workers` workers in turn.
async fn claim_at_once(s: &Store, workers: usize, claims: usize, max_workers: u32) -> Vec<Claim> {
    let mut set = JoinSet::new();
    for i in 0..claims {
        let s = s.clone();
        set.spawn(async move {
            let worker = format!("w{}", i % workers);
            s.claim_job(&worker, LEASE, max_workers).await
        });
    }
    let mut claimed = Vec::new();
    while let Some(done) = set.join_next().await {
        // A deadlock between claims would come back as an error here.
        if let Some(claim) = done.unwrap().unwrap() {
            claimed.push(claim);
        }
    }
    claimed
}

fn count<K: std::hash::Hash + Eq>(keys: impl IntoIterator<Item = K>) -> HashMap<K, usize> {
    let mut counts = HashMap::new();
    for key in keys {
        *counts.entry(key).or_default() += 1;
    }
    counts
}

#[tokio::test]
async fn parallel_claims_over_many_tenants_keep_every_limit() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    // Four tenants of two jobs at once each, over two repos of one each,
    // three jobs queued per repo: eight may run, of 24.
    let mut tenant_of = HashMap::new();
    for t in 0..4 {
        let id = tenant(s, &format!("t{t}"), Some(2)).await;
        for r in 0..2 {
            let repo = repo_in(s, &format!("t{t}-r{r}"), id, 1).await;
            tenant_of.insert(repo, id);
            for n in 0..3 {
                job(s, repo, n).await;
            }
        }
    }

    // Six workers of two jobs each: room for twelve, more than may run.
    let mut claimed = claim_at_once(s, 6, 24, 2).await;
    // A claim that met only busy tenants may come back empty, as at a poll:
    // the next one takes what is left. Never more than the limits allow.
    while let Some(claim) = s.claim_job("late", LEASE, ANY).await.unwrap() {
        claimed.push(claim);
    }

    assert_eq!(claimed.len(), 8, "two per tenant, one per repo");
    let jobs: HashSet<_> = claimed.iter().map(|c| c.job.id).collect();
    assert_eq!(jobs.len(), claimed.len(), "no job claimed twice");
    let per_repo = count(claimed.iter().map(|c| c.job.repo_id));
    assert!(per_repo.values().all(|&n| n == 1), "{per_repo:?}");
    let per_tenant = count(claimed.iter().map(|c| tenant_of[&c.job.repo_id]));
    assert_eq!(per_tenant.len(), 4);
    assert!(per_tenant.values().all(|&n| n == 2), "{per_tenant:?}");
    let per_worker = count(claimed.iter().map(|c| c.job.locked_by.clone().unwrap()));
    assert!(
        per_worker
            .iter()
            .all(|(worker, &n)| n <= 2 || worker == "late"),
        "{per_worker:?}"
    );
    db.drop().await;
}

#[tokio::test]
async fn parallel_claims_in_one_tenant_all_get_a_job() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let only = tenant(s, "only", None).await;
    let repo = repo_in(s, "r", only, 20).await;
    for n in 0..12 {
        job(s, repo, n).await;
    }

    // They take the tenant's lock in turn: a claim that finds it taken
    // waits for it rather than coming back empty.
    let claimed = claim_at_once(s, 12, 12, ANY).await;

    let jobs: HashSet<_> = claimed.iter().map(|c| c.job.id).collect();
    assert_eq!((claimed.len(), jobs.len()), (12, 12));
    db.drop().await;
}

#[tokio::test]
async fn one_worker_claiming_in_parallel_stays_within_max_workers() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    for t in 0..2 {
        let id = tenant(s, &format!("t{t}"), None).await;
        let repo = repo_in(s, &format!("r{t}"), id, 10).await;
        for n in 0..5 {
            job(s, repo, n).await;
        }
    }

    let claimed = claim_at_once(s, 1, 10, 3).await;

    assert_eq!(claimed.len(), 3, "the worker's own lock orders its claims");
    db.drop().await;
}

#[tokio::test]
async fn a_tenant_being_claimed_from_is_skipped_then_waited_for() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let acme = tenant(s, "acme", None).await;
    let globex = tenant(s, "globex", None).await;
    let a = repo_in(s, "a", acme, 10).await;
    let g = repo_in(s, "g", globex, 10).await;
    // Acme's job is the older: it would go first.
    let aj = job(s, a, 1).await;
    let gj = job(s, g, 1).await;

    let held = db.hold_tenant_claims(acme).await;
    // Acme is being claimed from: Globex's job is taken without waiting.
    let first = tokio::time::timeout(SETTLE * 10, s.claim_job("w1", LEASE, ANY))
        .await
        .expect("a claim does not wait for a tenant while another has work")
        .unwrap()
        .unwrap();
    assert_eq!(first.job.id, gj.id);

    // Only Acme has work left: the next claim waits for its lock.
    let waiting = tokio::spawn({
        let s = s.clone();
        async move { s.claim_job("w2", LEASE, ANY).await }
    });
    tokio::time::sleep(SETTLE).await;
    assert!(!waiting.is_finished(), "it waits for Acme's claim to end");
    held.release().await;
    let second = waiting.await.unwrap().unwrap().unwrap();
    assert_eq!(second.job.id, aj.id);
    db.drop().await;
}

#[tokio::test]
async fn a_repo_moves_to_another_tenant_once_no_claim_is_counting_its_jobs() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let acme = tenant(s, "acme", None).await;
    let globex = tenant(s, "globex", None).await;
    let a = repo_in(s, "a", acme, 1).await;

    // A claim in Acme is counting `a`'s running jobs: the move waits for
    // it, or `a` could run a job counted under each tenant.
    let held = db.hold_tenant_claims(acme).await;
    let moving = tokio::spawn({
        let s = s.clone();
        async move { s.set_repo_tenant_by(a, globex, &Actor::cli()).await }
    });
    tokio::time::sleep(SETTLE).await;
    assert!(!moving.is_finished(), "the move waits for Acme's claim");
    held.release().await;
    moving.await.unwrap().unwrap();

    // Moved: Globex's lock now guards its jobs, Acme's does not.
    let aj = job(s, a, 1).await;
    let held = db.hold_tenant_claims(acme).await;
    let claim = tokio::time::timeout(SETTLE * 10, s.claim_job("w", LEASE, ANY))
        .await
        .expect("Acme's lock no longer guards the moved repo")
        .unwrap()
        .unwrap();
    assert_eq!(claim.job.id, aj.id);
    held.release().await;
    db.drop().await;
}

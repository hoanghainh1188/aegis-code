//! The records the dashboard's KPIs come from (#170): the saved summary
//! records, read in one query with their job and repo, give what folding
//! every ledger's events gives, even when a record was not saved.

use aegis_ledger::{
    IssueId, IssueRecord, Kpi, LedgerEvent, LedgerStore, Outcome, Review, ReviewVerdict, Tier,
    TokenCounts,
};
use aegis_store::testing::test_db;
use aegis_store::{JobEnd, JobSource, KpiRecord, ModeName, NewJob, NewRepo, RepoId, Store};
use serde_json::json;

fn id(text: &str) -> IssueId {
    IssueId::parse(text).unwrap()
}

fn call(cost_usd: f64) -> LedgerEvent {
    LedgerEvent::ModelCall {
        tier: Tier::Core,
        model: "core".into(),
        tokens: TokenCounts {
            input: 10,
            cache_read: 90,
            ..TokenCounts::default()
        },
        cost_usd,
    }
}

fn finished(outcome: Outcome) -> LedgerEvent {
    LedgerEvent::Finished {
        outcome,
        wall_time_s: 60.0,
    }
}

fn accepted() -> LedgerEvent {
    LedgerEvent::Reviewed(Review {
        verdict: ReviewVerdict::Accepted,
        lines_edited: 0,
        review_minutes: 3.0,
        broke_tests: false,
    })
}

async fn repo(s: &Store, slug: &str, language: &str) -> RepoId {
    s.create_repo(&NewRepo {
        slug: slug.into(),
        url: format!("https://github.com/x/{slug}"),
        default_branch: "main".into(),
        language: language.into(),
        mode: ModeName::POC,
        max_concurrent_jobs: 1,
        config: json!({}),
    })
    .await
    .unwrap()
    .id
}

async fn job(s: &Store, repo: RepoId, key: &str) {
    let job = s
        .create_job(&NewJob {
            repo_id: repo,
            issue_ref: format!("x/y#{key}"),
            ledger_key: id(key),
            source: JobSource::Cli,
            priority: None,
            sla_deadline: None,
        })
        .await
        .unwrap();
    if key.ends_with("queued") {
        return;
    }
    s.end_job(job.id, JobEnd::Done(Outcome::PrOpened))
        .await
        .unwrap();
}

/// Appends `events` to `key`'s ledger, then saves the record of the first
/// `saved` of them, as `IssueLedger` does after `finished` and `reviewed`.
async fn ledger(s: &Store, key: &str, events: &[LedgerEvent], saved: Option<usize>) {
    let ledger = s.ledger();
    let issue = id(key);
    for event in events {
        ledger.append(&issue, event).await.unwrap();
    }
    if let Some(n) = saved {
        let record = IssueRecord::from_events(issue, &events[..n]);
        ledger.save_record(&record).await.unwrap();
    }
}

/// Saving the record before appending the rest, as when the last save
/// failed: the record is older than the events it misses.
async fn ledger_with_stale_record(s: &Store, key: &str, events: &[LedgerEvent], saved: usize) {
    let ledger = s.ledger();
    let issue = id(key);
    for event in &events[..saved] {
        ledger.append(&issue, event).await.unwrap();
    }
    let record = IssueRecord::from_events(issue.clone(), &events[..saved]);
    ledger.save_record(&record).await.unwrap();
    for event in &events[saved..] {
        ledger.append(&issue, event).await.unwrap();
    }
}

/// Every ledger's record folded from its events, as `aegis-local report` does.
async fn folded(s: &Store) -> Vec<IssueRecord> {
    let ledger = s.ledger();
    let mut out = Vec::new();
    for issue in ledger.issues().await.unwrap() {
        let events = ledger.events(&issue).await.unwrap();
        out.push(IssueRecord::from_events(issue, &events));
    }
    out
}

fn keyed(records: &[KpiRecord]) -> Vec<(String, Option<String>)> {
    let mut out: Vec<_> = records
        .iter()
        .map(|r| {
            (
                r.record.issue_id.to_string(),
                r.job
                    .as_ref()
                    .map(|j| format!("{}/{}", j.repo_slug, j.language)),
            )
        })
        .collect();
    out.sort();
    out
}

async fn seed(s: &Store) -> (RepoId, RepoId) {
    let typst = repo(s, "typst", "Rust").await;
    let scrapy = repo(s, "scrapy", "python").await;
    // Finished and saved, as a worker leaves a run.
    job(s, typst, "typst-1").await;
    let done = [call(1.0), finished(Outcome::PrOpened)];
    ledger(s, "typst-1", &done, Some(2)).await;
    // Finished, but the record's save failed.
    job(s, typst, "typst-2").await;
    let unsaved = [call(2.0), finished(Outcome::StoppedSteps)];
    ledger(s, "typst-2", &unsaved, None).await;
    // Reviewed after the record was saved, the new record not saved.
    job(s, scrapy, "scrapy-1").await;
    let reviewed = [call(0.5), finished(Outcome::PrOpened), accepted()];
    ledger_with_stale_record(s, "scrapy-1", &reviewed, 2).await;
    // Still running: events, no record.
    job(s, scrapy, "scrapy-2").await;
    ledger(s, "scrapy-2", &[call(4.0)], None).await;
    // Queued: no event yet, so not in the ledger.
    job(s, scrapy, "scrapy-queued").await;
    // A CLI run outside any job.
    let cli = [call(3.0), finished(Outcome::StoppedBudget)];
    ledger(s, "eval-7-r1", &cli, Some(2)).await;
    (typst, scrapy)
}

#[tokio::test]
async fn kpi_records_match_the_folded_ledger() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    seed(s).await;

    let got = s.kpi_records(None, None).await.unwrap();
    let ledger = folded(s).await;
    assert_eq!(
        Kpi::from_records(got.iter().map(|r| &r.record)),
        Kpi::from_records(&ledger)
    );
    // Each finished record is the folded one, the stale ones included.
    for record in ledger.iter().filter(|r| r.outcome.is_some()) {
        let mine = got.iter().find(|r| r.record.issue_id == record.issue_id);
        assert_eq!(mine.map(|r| &r.record), Some(record));
    }
    assert_eq!(
        keyed(&got),
        [
            ("EVAL-7-R1".to_owned(), None),
            ("SCRAPY-1".into(), Some("scrapy/python".into())),
            ("SCRAPY-2".into(), Some("scrapy/python".into())),
            ("TYPST-1".into(), Some("typst/Rust".into())),
            ("TYPST-2".into(), Some("typst/Rust".into())),
        ]
    );
    // The running job counts for nothing, but its repo shows.
    let running = got.iter().find(|r| r.record.issue_id == id("scrapy-2"));
    assert_eq!(running.unwrap().record.outcome, None);
    db.drop().await;
}

#[tokio::test]
async fn kpi_records_within_repos_leave_the_rest_out() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let (typst, _) = seed(s).await;

    let got = s.kpi_records(Some(&[typst]), None).await.unwrap();
    assert_eq!(
        keyed(&got),
        [
            ("TYPST-1".to_owned(), Some("typst/Rust".to_owned())),
            ("TYPST-2".into(), Some("typst/Rust".into())),
        ]
    );
    assert!(s.kpi_records(Some(&[]), None).await.unwrap().is_empty());
    db.drop().await;
}

/// #877: a scope reads its jobs alone, and their records are the folded
/// ones there too: the stale ones, and those of every repo.
#[tokio::test]
async fn kpi_records_in_a_scope_are_the_folded_ones() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let (typst, scrapy) = seed(s).await;

    let all = s.kpi_records(None, None).await.unwrap();
    let scoped = s.kpi_records(Some(&[typst, scrapy]), None).await.unwrap();
    let jobs: Vec<&KpiRecord> = all.iter().filter(|r| r.job.is_some()).collect();
    assert_eq!(scoped.iter().collect::<Vec<_>>(), jobs);
    db.drop().await;
}

/// #877: `since` leaves out the jobs created before it, and the runs
/// outside jobs.
#[tokio::test]
async fn kpi_records_since_leave_older_jobs_out() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    seed(s).await;
    let now = time::OffsetDateTime::now_utc();

    let recent = s
        .kpi_records(None, Some(now - time::Duration::hours(1)))
        .await
        .unwrap();
    assert_eq!(
        keyed(&recent),
        [
            ("SCRAPY-1".to_owned(), Some("scrapy/python".to_owned())),
            ("SCRAPY-2".into(), Some("scrapy/python".into())),
            ("TYPST-1".into(), Some("typst/Rust".into())),
            ("TYPST-2".into(), Some("typst/Rust".into())),
        ]
    );
    let later = s
        .kpi_records(None, Some(now + time::Duration::hours(1)))
        .await
        .unwrap();
    assert!(later.is_empty(), "{later:?}");
    db.drop().await;
}

/// #877: the ledgers whose record is stale are read together, in pages,
/// and each is folded from all of its own events.
#[tokio::test]
async fn stale_ledgers_are_read_in_one_go_across_pages() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let typst = repo(s, "typst", "Rust").await;
    job(s, typst, "typst-1").await;
    job(s, typst, "typst-2").await;
    // More events than a page holds, then its end; its record never saved.
    let mut long: Vec<LedgerEvent> = (0..1_001).map(|_| call(0.001)).collect();
    long.push(finished(Outcome::PrOpened));
    ledger(s, "typst-1", &long, None).await;
    ledger(
        s,
        "typst-2",
        &[call(2.0), finished(Outcome::StoppedSteps)],
        None,
    )
    .await;

    for got in [
        s.kpi_records(None, None).await.unwrap(),
        s.kpi_records(Some(&[typst]), None).await.unwrap(),
    ] {
        let ledger = folded(s).await;
        assert_eq!(
            got.iter().map(|r| r.record.clone()).collect::<Vec<_>>(),
            ledger
        );
        assert_eq!(got[0].record.model_calls, 1_001);
    }
    db.drop().await;
}

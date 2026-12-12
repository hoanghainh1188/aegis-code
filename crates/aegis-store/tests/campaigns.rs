//! Upgrade campaigns (#757): the ceiling covers every job at its cap, the
//! consumers fan out once, after the library's PR, from what is left of
//! it; a consumer whose repo's month is spent does not stop the others.

use std::time::Duration;

use aegis_ledger::{IssueId, LedgerEvent, LedgerStore, Outcome, Tier, TokenCounts};
use aegis_store::testing::test_db;
use aegis_store::{
    Actor, AttemptEnd, CampaignState, JobId, JobSource, JobStatus, ModeName, NewCampaign, NewJob,
    NewRepo, RepoId, Store, StoreError,
};

async fn repo(s: &Store, slug: &str) -> RepoId {
    s.create_repo(&NewRepo {
        slug: slug.into(),
        url: format!("https://github.com/acme/{slug}"),
        default_branch: "main".into(),
        language: "rust".into(),
        mode: ModeName::POC,
        max_concurrent_jobs: 10,
        config: serde_json::json!({}),
    })
    .await
    .unwrap()
    .id
}

fn upgrade(repo_id: RepoId, issue_ref: &str, key: &str) -> NewJob {
    NewJob {
        repo_id,
        issue_ref: issue_ref.into(),
        ledger_key: IssueId::parse(key).unwrap(),
        source: JobSource::Upgrade,
        priority: None,
        sla_deadline: None,
    }
}

fn campaign(library: RepoId, recipe: Option<&str>, consumers: &[RepoId], usd: f64) -> NewCampaign {
    NewCampaign {
        name: "money 2".into(),
        library_repo: library,
        library_recipe: recipe.map(str::to_owned),
        library: "shared-money".into(),
        from_version: "1".into(),
        to_version: "2.0".into(),
        recipe: "shared-money-2".into(),
        consumers: consumers.to_vec(),
        budget_usd: usd,
    }
}

fn consumer_jobs(consumers: &[RepoId]) -> Vec<NewJob> {
    consumers
        .iter()
        .map(|r| {
            upgrade(
                *r,
                "upgrade:shared-money-2 shared-money 1 2.0 campaign-1",
                &format!("money-{}", r.0),
            )
        })
        .collect()
}

/// Claims the library's job and opens its PR, spending `usd`.
async fn library_pr(s: &Store, job: JobId, usd: f64) {
    let c = s
        .claim_job("w", Duration::from_secs(60), 10)
        .await
        .unwrap()
        .expect("the library's job");
    assert_eq!(c.job.id, job);
    let call = LedgerEvent::ModelCall {
        tier: Tier::Core,
        model: "m".into(),
        tokens: TokenCounts::default(),
        cost_usd: usd,
    };
    s.ledger().append(&c.job.ledger_key, &call).await.unwrap();
    s.finish_attempt(
        &c.run,
        "w",
        &AttemptEnd::Done {
            outcome: Outcome::PrOpened,
            reason: None,
            pr_url: Some("https://github.com/acme/shared-money/pull/1".into()),
            patch: None,
            diagnosis: None,
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn the_consumers_fan_out_from_what_the_library_left_of_the_ceiling() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let library = repo(s, "shared-money").await;
    let consumers = [repo(s, "svc-cart").await, repo(s, "svc-invoice").await];
    let lib_job = upgrade(library, "upgrade:lib-2 shared-money 1 2.0", "lib-2");
    let actor = Actor::system();

    // $4 a job: 3 jobs need $12.
    let low = campaign(library, Some("lib-2"), &consumers, 11.0);
    let err = s
        .create_campaign_by(&low, Some(&lib_job), &actor)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            StoreError::Invalid {
                field: "budget_usd",
                ..
            }
        ),
        "{err}"
    );

    let c = s
        .create_campaign_by(
            &campaign(library, Some("lib-2"), &consumers, 12.0),
            Some(&lib_job),
            &actor,
        )
        .await
        .unwrap();
    assert_eq!(c.state, CampaignState::Library);
    let lib = c.library_job.expect("the library's job");

    // The library's PR spent $5: $7 left does not cover two jobs at $4.
    library_pr(s, lib, 5.0).await;
    assert_eq!(
        s.campaign_library_merged("https://github.com/acme/shared-money/pull/1")
            .await
            .unwrap(),
        vec![c.id]
    );
    // Said again, it changes nothing.
    assert!(
        s.campaign_library_merged("https://github.com/acme/shared-money/pull/1")
            .await
            .unwrap()
            .is_empty()
    );
    let err = s
        .fan_out_campaign_by(c.id, &consumer_jobs(&consumers), &actor)
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::BudgetSpent(_)), "{err}");
    let kept = s.campaign(c.id).await.unwrap().unwrap();
    assert_eq!(kept.state, CampaignState::LibraryMerged);
    assert!(kept.consumers.iter().all(|x| x.job.is_none()));
    assert!((s.campaign_spent(c.id).await.unwrap() - 5.0).abs() < 1e-9);
}

#[tokio::test]
async fn a_consumer_whose_month_is_spent_stops_none_of_the_others() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let library = repo(s, "shared-money").await;
    let consumers = [
        repo(s, "svc-cart").await,
        repo(s, "svc-invoice").await,
        repo(s, "svc-refund").await,
    ];
    let actor = Actor::system();
    // The invoice service's month leaves less than a job's cap.
    s.set_monthly_budget_by(consumers[1], Some(1.0), &actor)
        .await
        .unwrap();
    let c = s
        .create_campaign_by(&campaign(library, None, &consumers, 12.0), None, &actor)
        .await
        .unwrap();
    assert_eq!(c.library_job, None);

    // The jobs must be the campaign's consumers, in its order.
    let mut wrong = consumer_jobs(&consumers);
    wrong.reverse();
    assert!(matches!(
        s.fan_out_campaign_by(c.id, &wrong, &actor).await,
        Err(StoreError::Invalid { field: "jobs", .. })
    ));

    let done = s
        .fan_out_campaign_by(c.id, &consumer_jobs(&consumers), &actor)
        .await
        .unwrap();
    assert_eq!(done.state, CampaignState::FannedOut);
    assert_eq!(done.published_by.as_deref(), Some(actor.name.as_str()));
    let mut statuses = Vec::new();
    for consumer in &done.consumers {
        let job = s.job(consumer.job.unwrap()).await.unwrap().unwrap();
        statuses.push(job.status);
    }
    assert_eq!(
        statuses,
        [JobStatus::Queued, JobStatus::Cancelled, JobStatus::Queued]
    );
    assert_eq!(done.jobs().len(), 3);
    assert!(matches!(
        s.fan_out_campaign_by(c.id, &consumer_jobs(&consumers), &actor)
            .await,
        Err(StoreError::Conflict(_))
    ));
}

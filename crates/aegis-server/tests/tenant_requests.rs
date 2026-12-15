//! #847: a request's store is held by Postgres to the tenants its user may
//! act in, the tenants it administers and those of the repos it has a role
//! in, so a query that forgot its `WHERE tenant_id` still cannot reach
//! another tenant's rows. The platform's admin is held to none.

use crate::common;

use aegis_server::api::router;
use aegis_server::auth::Access;
use aegis_store::testing::test_db;
use aegis_store::{
    Actor, ActorKind, ModeName, NewRepo, RepoId, RepoRole, Store, TenantId, User, UserKind,
};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

async fn tenant(s: &Store, slug: &str) -> TenantId {
    s.create_tenant_by(slug, slug, &Actor::cli())
        .await
        .unwrap()
        .id
}

async fn repo_in(s: &Store, slug: &str, tenant: TenantId) -> RepoId {
    s.create_repo_in_by(
        &NewRepo {
            slug: slug.into(),
            url: format!("https://github.com/x/{slug}"),
            default_branch: "main".into(),
            language: "rust".into(),
            mode: ModeName::POC,
            max_concurrent_jobs: 2,
            config: json!({}),
        },
        tenant,
        &Actor::cli(),
    )
    .await
    .unwrap()
    .id
}

async fn user(s: &Store, email: &str) -> User {
    s.sign_in(&format!("sub-{email}"), email, true)
        .await
        .unwrap()
}

async fn access(s: &Store, email: &str) -> Access {
    Access::load(s, &user(s, email).await, ActorKind::User)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_user_is_held_to_the_tenants_it_may_act_in() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let acme = tenant(s, "acme").await;
    let globex = tenant(s, "globex").await;
    let acme_app = repo_in(s, "acme-app", acme).await;
    let globex_app = repo_in(s, "globex-app", globex).await;

    // A role in one of acme's repos and globex's admin: both tenants.
    user(s, "both@x.test").await;
    common::grant(s, "both@x.test", acme_app, RepoRole::Viewer).await;
    s.set_tenant_admin_by(globex, UserKind::Person, "both@x.test", true, &Actor::cli())
        .await
        .unwrap();
    let both = access(s, "both@x.test").await;
    assert_eq!(both.tenants(), Some(&[acme, globex][..]));
    assert!(both.store(s).repo(globex_app).await.unwrap().is_some());

    // A role in acme only: globex's repo is out of its store's sight.
    user(s, "dev@acme.test").await;
    common::grant(s, "dev@acme.test", acme_app, RepoRole::Maintainer).await;
    let dev = access(s, "dev@acme.test").await;
    assert_eq!(dev.tenants(), Some(&[acme][..]));
    let held = dev.store(s);
    assert!(held.repo(acme_app).await.unwrap().is_some());
    assert!(held.repo(globex_app).await.unwrap().is_none());

    // Rights nowhere: no tenant at all.
    let nobody = access(s, "nobody@x.test").await;
    assert_eq!(nobody.tenants(), Some(&[][..]));
    assert!(nobody.store(s).repo(acme_app).await.unwrap().is_none());

    // The platform's admin: every tenant.
    common::admin(s, "root@x.test").await;
    let root = access(s, "root@x.test").await;
    assert_eq!(root.tenants(), None);
    assert!(root.store(s).repo(globex_app).await.unwrap().is_some());
    db.drop().await;
}

#[tokio::test]
async fn a_request_lists_only_its_users_tenants() {
    let Some(db) = test_db().await else { return };
    let s = &db.store;
    let acme = tenant(s, "acme").await;
    let globex = tenant(s, "globex").await;
    let acme_app = repo_in(s, "acme-app", acme).await;
    repo_in(s, "globex-app", globex).await;
    s.set_tenant_admin_by(acme, UserKind::Person, "ops@acme.test", true, &Actor::cli())
        .await
        .unwrap();
    let ops = common::sign_in(s, "ops@acme.test").await;
    let app = router(s.clone(), common::auth(s));

    let request = Request::get("/admin/repos")
        .header(header::HOST, "localhost:8080")
        .header(header::COOKIE, &ops.cookie)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(
        body.contains("acme-app") && !body.contains("globex-app"),
        "{body}"
    );
    // And a page of another tenant's repo is not found.
    let request = Request::get(format!("/admin/repos/{}", acme_app.0 + 1))
        .header(header::HOST, "localhost:8080")
        .header(header::COOKIE, &ops.cookie)
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    db.drop().await;
}

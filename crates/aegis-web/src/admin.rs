//! The admin pages (#329): every registered repo, and who has which role
//! in each, changed from here as `aegis-server grant|revoke` changes it
//! ([`Store::set_repo_role`], which checks the name and audits). Only an
//! admin: for anyone else `/admin/*` is not found, page or form.

use crate::auth::TenantStore;
use aegis_store::{Repo, RepoId, RepoMember, RepoPause, RepoRole, Store, UserKind};
use askama::Template;
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect};
use axum::{Extension, Form};
use serde::Deserialize;

use super::dashboard::all_repos;
use super::repo_admin::{RepoAdminExt, clone_part_of, settings_of};
use super::webhooks::{self, WebhookRow};
use super::{Me, Nonce, WebError, WebResult, render};
use crate::auth::Access;
use crate::auth::cli::kind_of;

/// The roles a form may give, as `grant` takes them; the least first, so
/// the form starts on it.
const ROLES: [&str; 3] = ["viewer", "reviewer", "maintainer"];
/// The webhooks shown on a repo's page.
const SHOWN_WEBHOOKS: u32 = 20;

/// For a page of one repo (#525): its tenant's admins too.
pub(crate) fn repo_admin_only(access: &Access, repo: RepoId) -> Result<(), WebError> {
    if access.administers(repo) {
        Ok(())
    } else {
        Err(WebError::not_found("page"))
    }
}

pub(crate) fn admin_only(access: &Access) -> Result<(), WebError> {
    if access.is_admin() {
        Ok(())
    } else {
        // As if the pages did not exist.
        Err(WebError::not_found("page"))
    }
}

async fn repo_of(store: &Store, id: i64) -> Result<Repo, WebError> {
    store
        .repo(RepoId(id))
        .await?
        .ok_or_else(|| WebError::not_found(format!("repo {id}")))
}

#[derive(Template)]
#[template(path = "admin_repos.html")]
struct ReposPage<'a> {
    nonce: &'a str,
    me: &'a Me,
    repos: Vec<Repo>,
    /// Whether repos can be added here (#330).
    can_edit: bool,
    /// The paused ones' ids (#374).
    paused: Vec<i64>,
}

impl ReposPage<'_> {
    fn is_paused(&self, id: &RepoId) -> bool {
        self.paused.contains(&id.0)
    }
}

pub async fn repos(
    TenantStore(store): TenantStore,
    Extension(nonce): Extension<Nonce>,
    Extension(access): Extension<Access>,
    Extension(me): Extension<Me>,
    Extension(admin): RepoAdminExt,
) -> WebResult {
    if !access.administers_any() {
        return Err(WebError::not_found("page"));
    }
    render(&ReposPage {
        nonce: nonce.as_str(),
        me: &me,
        repos: all_repos(&store)
            .await?
            .into_values()
            .filter(|r| access.administers(r.id))
            .collect(),
        // Adding repos takes the modes and the secrets: the platform's.
        can_edit: admin.is_some() && access.is_admin(),
        paused: store
            .paused_repos()
            .await?
            .into_iter()
            .map(|p| p.repo_id.0)
            .collect(),
    })
}

struct MemberRow {
    name: String,
    service: bool,
    role: &'static str,
    granted_at: String,
}

impl From<RepoMember> for MemberRow {
    fn from(m: RepoMember) -> Self {
        Self {
            service: m.kind == UserKind::Service,
            name: m.name,
            role: m.role.as_str(),
            granted_at: crate::when::minute(m.granted_at),
        }
    }
}

#[derive(Template)]
#[template(path = "admin_repo.html")]
struct RepoPage<'a> {
    nonce: &'a str,
    me: &'a Me,
    repo: Repo,
    members: Vec<MemberRow>,
    roles: [&'static str; 3],
    notice: Option<&'static str>,
    /// The repo as a repo file, in TOML (#330).
    settings: String,
    /// The clone part, rendered: it also answers alone while polled.
    clone: String,
    /// The pre-flight check part (#599), rendered the same way.
    preflight: String,
    can_edit: bool,
    /// What became of its recent webhooks (#373).
    webhooks: Vec<WebhookRow>,
    /// Who paused it and why (#374); `None` while it runs.
    pause: Option<PauseView>,
}

struct PauseView {
    at: String,
    by: String,
    reason: Option<String>,
}

impl From<RepoPause> for PauseView {
    fn from(p: RepoPause) -> Self {
        Self {
            at: crate::when::minute(p.at),
            by: p.by,
            reason: p.reason,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct RepoQuery {
    #[serde(default)]
    done: String,
}

pub async fn repo(
    TenantStore(store): TenantStore,
    Extension(nonce): Extension<Nonce>,
    Extension(access): Extension<Access>,
    Extension(me): Extension<Me>,
    Extension(admin): RepoAdminExt,
    Path(id): Path<i64>,
    Query(q): Query<RepoQuery>,
) -> WebResult {
    let repo = repo_of(&store, id).await?;
    repo_admin_only(&access, repo.id)?;
    let repo_id = repo.id;
    let members = store.repo_members(repo_id).await?;
    // A fixed message per word, never the request's own text.
    let notice = match q.done.as_str() {
        "granted" => Some("Role given; it applies from their next request."),
        "revoked" => Some("Role taken away; it applies from their next request."),
        "added" if admin.is_none() => Some("Repo added; its clone is being made below."),
        "updated" => Some("Repo changed; its clone is being fetched below."),
        "paused" => Some("Repo paused: its queued jobs wait until it is resumed."),
        "resumed" => Some("Repo resumed: its queued jobs run again."),
        "added" if admin.is_some() => Some(
            "Repo added, paused: its clone is being made, then its pre-flight check runs; \
             turn it on below once the check passes.",
        ),
        "preflight" => Some("Pre-flight check started; its results come in below."),
        "preflight-running" => {
            Some("A pre-flight check is running already; its results are below.")
        }
        "activated" => Some("Repo turned on: it takes jobs from now on."),
        _ => None,
    };
    let settings = settings_of(&repo);
    let clone = clone_part_of(&store, repo.id)
        .await?
        .render()
        .map_err(|e| {
            tracing::error!(error = %e, "web: clone part");
            WebError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
        })?;
    let preflight = super::preflight::part_of(&store, &me, repo.id, admin.is_some())
        .await?
        .render()
        .map_err(|e| {
            tracing::error!(error = %e, "web: pre-flight part");
            WebError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
        })?;
    render(&RepoPage {
        nonce: nonce.as_str(),
        me: &me,
        repo,
        members: members.into_iter().map(MemberRow::from).collect(),
        roles: ROLES,
        notice,
        settings,
        clone,
        preflight,
        can_edit: admin.is_some() && access.is_admin(),
        webhooks: webhooks::rows(&store, repo_id, SHOWN_WEBHOOKS).await?,
        pause: store.repo_pause(repo_id).await?.map(PauseView::from),
    })
}

#[derive(Debug, Deserialize)]
pub struct GrantForm {
    who: String,
    role: String,
}

pub async fn grant(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    Form(form): Form<GrantForm>,
) -> WebResult {
    let repo = repo_of(&store, id).await?;
    repo_admin_only(&access, repo.id)?;
    let role = RepoRole::parse(&form.role).ok_or_else(|| {
        WebError::new(
            StatusCode::BAD_REQUEST,
            format!("unknown role `{}`: maintainer, reviewer, viewer", form.role),
        )
    })?;
    let who = form.who.trim();
    store
        .set_repo_role(kind_of(who), who, repo.id, Some(role), &access.actor)
        .await?;
    Ok(Redirect::to(&format!("/admin/repos/{id}?done=granted")).into_response())
}

#[derive(Debug, Deserialize)]
pub struct RevokeForm {
    who: String,
}

pub async fn revoke(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    Form(form): Form<RevokeForm>,
) -> WebResult {
    let repo = repo_of(&store, id).await?;
    repo_admin_only(&access, repo.id)?;
    let who = form.who.trim();
    store
        .set_repo_role(kind_of(who), who, repo.id, None, &access.actor)
        .await?;
    Ok(Redirect::to(&format!("/admin/repos/{id}?done=revoked")).into_response())
}

#[derive(Debug, Deserialize)]
pub struct PauseForm {
    #[serde(default)]
    reason: String,
    /// A checkbox: present when ticked.
    #[serde(default)]
    cancel_queued: Option<String>,
}

/// Pauses the repo (#374), as `aegis-server repo pause` does.
pub async fn pause(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    Form(form): Form<PauseForm>,
) -> WebResult {
    let repo = repo_of(&store, id).await?;
    repo_admin_only(&access, repo.id)?;
    store
        .pause_repo_by(
            repo.id,
            Some(form.reason.as_str()),
            form.cancel_queued.is_some(),
            &access.actor,
        )
        .await?;
    Ok(Redirect::to(&format!("/admin/repos/{id}?done=paused")).into_response())
}

/// Resumes the repo (#374), as `aegis-server repo resume` does.
pub async fn resume(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> WebResult {
    let repo = repo_of(&store, id).await?;
    repo_admin_only(&access, repo.id)?;
    store.resume_repo_by(repo.id, &access.actor).await?;
    Ok(Redirect::to(&format!("/admin/repos/{id}?done=resumed")).into_response())
}

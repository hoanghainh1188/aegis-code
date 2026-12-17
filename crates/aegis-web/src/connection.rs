//! A repo's connection to its forge (#331), for the admin: where the
//! forge sends webhooks and which events to turn on, whether each secret
//! the repo needs is in the store (never its value), what became of the
//! repo's last webhooks, and, on demand, a check of its tokens and URL
//! against the forge's API. With `[web] make_webhooks` (#376), the admin
//! makes the webhooks from here with a token given for that once: used
//! for the request and dropped, never kept, logged, audited or shown; the
//! secret they are signed with is the server's and never reaches the
//! browser.

use crate::auth::TenantStore;
use aegis_lifecycle::ForkPlatform;
use aegis_pr::{
    AzureDevOps, Bitbucket, BitbucketDataCenter, GitHub, GitLab, HookDone, PrError, RepoAccess,
};
use aegis_store::{BadSignatures, Repo, Store};
use askama::Template;
use axum::extract::rejection::ExtensionRejection;
use axum::extract::{FromRequestParts, Path, Query};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Redirect};
use axum::{Extension, Form};
use serde::Deserialize;

use super::admin::admin_only;
use super::repo_admin::{RepoAdmin, RepoAdminExt, editing, repo_of};
use super::webhooks::{self, WebhookRow};
use super::{Me, Nonce, WebError, WebResult, render};
use crate::auth::{Access, Auth};
use crate::repo_cli::RepoFile;
use crate::secret_mask::masked;
use aegis_app::forge::{
    AZURE_DEVOPS_COMMENT_TOKEN_ENV, AZURE_DEVOPS_SECRET_ENV, BITBUCKET_COMMENT_TOKEN_ENV,
    BITBUCKET_DC_COMMENT_TOKEN_ENV, BITBUCKET_DC_SECRET_ENV, BITBUCKET_SECRET_ENV,
    COMMENT_TOKEN_ENV, GITHUB_SECRET_ENV, GITLAB_COMMENT_TOKEN_ENV, GITLAB_TOKEN_ENV,
    azure_project_and_repo, owner_and_name, project_path,
};

/// The webhooks shown on the page.
const SHOWN_WEBHOOKS: u32 = 10;
/// Bad signatures counted over this many hours.
const BAD_SIGNATURE_HOURS: i32 = 24;

/// What a repo's forge is, and what it needs there.
struct Forge {
    /// `github`, `gitlab` or `bitbucket`, as in the webhook's path.
    name: &'static str,
    webhook_secret: &'static str,
    comment_token: &'static str,
    /// Events to turn on for the repo's own project.
    repo_events: &'static [&'static str],
    /// Events to turn on for the fork, for review rounds.
    fork_events: &'static [&'static str],
    /// The same, as the forge's API names them (#376).
    repo_hook_events: &'static [&'static str],
    fork_hook_events: &'static [&'static str],
    /// What a token needs to make webhooks there.
    hook_right: &'static str,
}

const GITHUB: Forge = Forge {
    name: "github",
    webhook_secret: GITHUB_SECRET_ENV,
    comment_token: COMMENT_TOKEN_ENV,
    repo_events: &["Issues", "Workflow runs"],
    fork_events: &[
        "Pull request reviews",
        "Pull request review comments",
        "Issue comments",
    ],
    repo_hook_events: &["issues", "workflow_run"],
    fork_hook_events: &[
        "pull_request_review",
        "pull_request_review_comment",
        "issue_comment",
    ],
    hook_right: "the admin:repo_hook scope (fine-grained: Webhooks read and write), or admin of the repository",
};

const GITLAB: Forge = Forge {
    name: "gitlab",
    webhook_secret: GITLAB_TOKEN_ENV,
    comment_token: GITLAB_COMMENT_TOKEN_ENV,
    repo_events: &["Issues events", "Pipeline events"],
    fork_events: &["Comments"],
    repo_hook_events: &["issues_events", "pipeline_events"],
    fork_hook_events: &["note_events"],
    hook_right: "the Maintainer role on the project and the api scope",
};

/// Bitbucket Cloud (#634): review rounds only, on the fork; its issues
/// and pipelines make no jobs. Its webhooks are made by hand.
const BITBUCKET: Forge = Forge {
    name: "bitbucket",
    webhook_secret: BITBUCKET_SECRET_ENV,
    comment_token: BITBUCKET_COMMENT_TOKEN_ENV,
    repo_events: &[],
    fork_events: &[
        "Pull request: Comment created",
        "Pull request: Changes request created",
        "Pull request: Merged",
    ],
    repo_hook_events: &[],
    fork_hook_events: &[
        "pullrequest:comment_created",
        "pullrequest:changes_request_created",
        "pullrequest:fulfilled",
    ],
    hook_right: "the admin role on the repository",
};

/// Bitbucket Data Center (#635): as Bitbucket Cloud, under its own
/// endpoint and secrets.
const BITBUCKET_DC: Forge = Forge {
    name: "bitbucket-dc",
    webhook_secret: BITBUCKET_DC_SECRET_ENV,
    comment_token: BITBUCKET_DC_COMMENT_TOKEN_ENV,
    repo_events: &[],
    fork_events: &[
        "Pull request: Comment added",
        "Pull request: Reviewer needs work",
        "Pull request: Merged",
    ],
    repo_hook_events: &[],
    fork_hook_events: &["pr:comment:added", "pr:reviewer:needs_work", "pr:merged"],
    hook_right: "the admin permission on the repository",
};

/// Azure DevOps (#636): review rounds only, on the fork, from a service
/// hook made by hand in the project's settings.
const AZURE_DEVOPS: Forge = Forge {
    name: "azure-devops",
    webhook_secret: AZURE_DEVOPS_SECRET_ENV,
    comment_token: AZURE_DEVOPS_COMMENT_TOKEN_ENV,
    repo_events: &[],
    fork_events: &["Pull request commented on", "Pull request updated"],
    repo_hook_events: &[],
    fork_hook_events: &[
        "ms.vss-code.git-pullrequest-comment-event",
        "git.pullrequest.updated",
    ],
    hook_right: "the Edit subscriptions permission on the project",
};

fn forge_of(platform: ForkPlatform) -> &'static Forge {
    match platform {
        ForkPlatform::GitHub => &GITHUB,
        ForkPlatform::GitLab => &GITLAB,
        ForkPlatform::Bitbucket => &BITBUCKET,
        ForkPlatform::BitbucketDataCenter => &BITBUCKET_DC,
        ForkPlatform::AzureDevOps => &AZURE_DEVOPS,
    }
}

/// A secret the repo needs: its name and whether the store has it.
struct SecretRow {
    name: String,
    purpose: &'static str,
    set: bool,
}

/// One check's result.
pub struct CheckRow {
    pub name: &'static str,
    /// `pass`, `fail` or `skip`.
    pub state: &'static str,
    pub detail: String,
}

fn pass(name: &'static str, detail: impl Into<String>) -> CheckRow {
    CheckRow {
        name,
        state: "pass",
        detail: detail.into(),
    }
}

fn fail(name: &'static str, detail: impl Into<String>) -> CheckRow {
    CheckRow {
        name,
        state: "fail",
        detail: detail.into(),
    }
}

fn skip(name: &'static str, detail: impl Into<String>) -> CheckRow {
    CheckRow {
        name,
        state: "skip",
        detail: detail.into(),
    }
}

struct BadRow {
    source: &'static str,
    count: i64,
    last: String,
}

impl From<BadSignatures> for BadRow {
    fn from(b: BadSignatures) -> Self {
        Self {
            source: b.source.as_str(),
            count: b.count,
            last: crate::when::second(b.last),
        }
    }
}

#[derive(Template)]
#[template(path = "admin_repo_connection.html")]
struct ConnectionPage<'a> {
    nonce: &'a str,
    me: &'a Me,
    repo: &'a Repo,
    forge: &'static Forge,
    payload_url: String,
    /// `[auth] public_url` is not set: the payload URL is only a pattern.
    no_public_url: bool,
    fork: String,
    secrets: Vec<SecretRow>,
    checks: Option<Vec<CheckRow>>,
    webhooks: Vec<WebhookRow>,
    bad_signatures: Vec<BadRow>,
    bad_hours: i32,
    /// `[web] make_webhooks` (#376).
    can_make_webhooks: bool,
    /// What the last making did, said once.
    made: Option<&'static str>,
}

async fn is_set(admin: &RepoAdmin, name: &str) -> bool {
    matches!(admin.secrets.get_or_load(name).await, Ok(Some(_)))
}

async fn token(admin: &RepoAdmin, name: &str) -> Option<String> {
    admin
        .secrets
        .get_or_load(name)
        .await
        .ok()
        .flatten()
        .map(|t| t.expose().to_owned())
        .filter(|t| !t.is_empty())
}

/// Who the page is drawn for: the response's CSP nonce, the signed-in
/// person and the sign-in config the payload URL is read from.
pub struct Viewer {
    nonce: Nonce,
    me: Me,
    auth: Auth,
}

impl<S: Send + Sync> FromRequestParts<S> for Viewer {
    type Rejection = ExtensionRejection;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Extension(nonce) = Extension::<Nonce>::from_request_parts(parts, state).await?;
        let Extension(me) = Extension::<Me>::from_request_parts(parts, state).await?;
        let Extension(auth) = Extension::<Auth>::from_request_parts(parts, state).await?;
        Ok(Self { nonce, me, auth })
    }
}

async fn page(
    store: &Store,
    admin: &RepoAdmin,
    viewer: &Viewer,
    repo: &Repo,
    checks: Option<Vec<CheckRow>>,
    made: Option<&'static str>,
) -> WebResult {
    let Viewer { nonce, me, auth } = viewer;
    let file = RepoFile::of(repo).map_err(|e| {
        tracing::error!(repo = %repo.slug, error = %e, "web: stored repo does not read back");
        WebError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Internal server error",
        )
    })?;
    let (fork, app) = file
        .settings
        .connection(&repo.url)
        .map_err(|e| WebError::new(axum::http::StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let fork = &fork;
    let forge = forge_of(fork.platform);
    let mut secrets = Vec::new();
    for (name, purpose) in [
        (
            forge.webhook_secret,
            "checks that a webhook comes from the forge",
        ),
        (
            fork.token_env.as_str(),
            "the fork: pushes the agent's branches, opens PRs",
        ),
        (
            forge.comment_token,
            "comments on the repo's issues; checks who asks for a review round",
        ),
    ] {
        // On the app path the fork row has no secret: the app's tokens
        // are minted per use (ADR 0017).
        if name.is_empty() && app.is_some() {
            continue;
        }
        secrets.push(SecretRow {
            name: name.to_owned(),
            purpose,
            set: is_set(admin, name).await,
        });
    }
    let public = auth.public_url();
    let base = if public.is_empty() {
        "https://<public_url>"
    } else {
        public.as_str()
    };
    render(&ConnectionPage {
        nonce: nonce.as_str(),
        me,
        repo,
        forge,
        payload_url: format!("{}/webhooks/{}", base, forge.name),
        no_public_url: public.is_empty(),
        fork: fork.path(),
        secrets,
        checks,
        webhooks: webhooks::rows(store, repo.id, SHOWN_WEBHOOKS).await?,
        bad_signatures: store
            .bad_signatures(BAD_SIGNATURE_HOURS)
            .await?
            .into_iter()
            .map(BadRow::from)
            .collect(),
        bad_hours: BAD_SIGNATURE_HOURS,
        can_make_webhooks: admin.make_webhooks,
        made,
    })
}

pub async fn show(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    viewer: Viewer,
    Extension(admin): RepoAdminExt,
    Path(id): Path<i64>,
    Query(q): Query<MadeQuery>,
) -> WebResult {
    admin_only(&access)?;
    let admin = editing(admin)?;
    let repo = repo_of(&store, id).await?;
    // A fixed message per word, never the request's own text.
    let made = match q.made.as_str() {
        "created" => Some(
            "Webhook created. GitHub sends a ping at once: it shows below as \"ping: connected\".",
        ),
        "updated" => Some(
            "Webhook updated: the one already pointing at this server now has the events and secret it needs.",
        ),
        _ => None,
    };
    page(&store, &admin, &viewer, &repo, None, made).await
}

#[derive(Debug, Default, Deserialize)]
pub struct MadeQuery {
    #[serde(default)]
    made: String,
}

pub async fn check(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    viewer: Viewer,
    Extension(admin): RepoAdminExt,
    Path(id): Path<i64>,
) -> WebResult {
    admin_only(&access)?;
    let admin = editing(admin)?;
    let repo = repo_of(&store, id).await?;
    let checks = run_checks(&store, &admin, &repo).await;
    tracing::info!(repo = %repo.slug, by = %access.actor.name, "repo connection checked");
    page(&store, &admin, &viewer, &repo, Some(checks), None).await
}

/// The webhook form (#376). Not `Debug`: the token is never printed.
#[derive(Deserialize)]
pub struct HookForm {
    /// `repo` or `fork`.
    #[serde(default)]
    place: String,
    #[serde(default)]
    token: String,
}

fn bad(message: impl Into<String>) -> WebError {
    WebError::new(StatusCode::BAD_REQUEST, message)
}

/// Makes, or updates, the repo's or the fork's webhook to this server,
/// with the token the admin gave for that once.
pub async fn make_webhooks(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    Extension(auth): Extension<Auth>,
    Extension(admin): RepoAdminExt,
    Path(id): Path<i64>,
    Form(form): Form<HookForm>,
) -> WebResult {
    admin_only(&access)?;
    let admin = editing(admin)?;
    if !admin.make_webhooks {
        // As if the form did not exist: it is off unless turned on.
        return Err(WebError::not_found("page"));
    }
    let repo = repo_of(&store, id).await?;
    let given = form.token.trim();
    if given.is_empty() {
        return Err(bad(
            "give a token that may manage the webhooks: it is used once and not kept",
        ));
    }
    let file =
        RepoFile::of(&repo).map_err(|_| bad("the repo's settings do not read as a repo file"))?;
    let (fork, _) = file.settings.connection(&repo.url).map_err(bad)?;
    let fork = &fork;
    let forge = forge_of(fork.platform);
    // The token and the secret go to the forge the server is configured
    // with, never to an API root a repo's settings name.
    let api = match fork.platform {
        ForkPlatform::GitHub => admin.github_api.clone(),
        ForkPlatform::GitLab => admin.gitlab_api.clone(),
        ForkPlatform::Bitbucket | ForkPlatform::BitbucketDataCenter => {
            return Err(bad(
                "Bitbucket webhooks are made by hand, in the repository's settings",
            ));
        }
        ForkPlatform::AzureDevOps => {
            return Err(bad(
                "Azure DevOps service hooks are made by hand, in the project's settings",
            ));
        }
    };
    let (path, events) = match form.place.as_str() {
        "repo" => {
            let path = upstream_path(fork.platform, &repo.url).ok_or_else(|| {
                bad(format!(
                    "`{}` is not a {} repository URL",
                    repo.url, forge.name
                ))
            })?;
            (path, forge.repo_hook_events)
        }
        "fork" if fork.api.trim_end_matches('/') == api.trim_end_matches('/') => {
            (fork.path(), forge.fork_hook_events)
        }
        "fork" => {
            return Err(bad(format!(
                "the fork is on `{}`, not on the forge this server is configured with: make its webhook by hand",
                fork.api
            )));
        }
        _ => return Err(bad("place: `repo` or `fork`")),
    };
    let public = auth.public_url();
    if public.is_empty() {
        return Err(bad(
            "set the server's `[auth] public_url` first: it is where the forge sends webhooks",
        ));
    }
    let Some(secret) = token(&admin, forge.webhook_secret).await else {
        return Err(bad(format!(
            "the secret store has no `{}`, the webhook's secret: add it first",
            forge.webhook_secret
        )));
    };
    let url = format!("{public}/webhooks/{}", forge.name);
    let done = match fork.platform {
        ForkPlatform::GitHub => {
            let (owner, name) = path.split_once('/').unwrap_or((path.as_str(), ""));
            match GitHub::new(&api, owner, name, given) {
                Ok(gh) => gh.ensure_hook(&url, &secret, events).await,
                Err(e) => Err(e),
            }
        }
        ForkPlatform::GitLab => match GitLab::new(&api, &path, given) {
            Ok(gl) => gl.ensure_hook(&url, &secret, events).await,
            Err(e) => Err(e),
        },
        ForkPlatform::Bitbucket | ForkPlatform::BitbucketDataCenter => {
            return Err(bad(
                "Bitbucket webhooks are made by hand, in the repository's settings",
            ));
        }
        ForkPlatform::AzureDevOps => {
            return Err(bad(
                "Azure DevOps service hooks are made by hand, in the project's settings",
            ));
        }
    };
    let (hook, created) = match done {
        Ok(HookDone::Created(hook)) => (hook, true),
        Ok(HookDone::Updated(hook)) => (hook, false),
        Err(e) => {
            let said = hook_refusal(&e, forge, &path, given, &secret);
            tracing::info!(repo = %repo.slug, place = %form.place, why = %said, "webhook not made");
            return Err(WebError::new(StatusCode::BAD_GATEWAY, said));
        }
    };
    store
        .audit_webhook_made_by(repo.id, &form.place, hook, created, &access.actor)
        .await?;
    tracing::info!(repo = %repo.slug, place = %form.place, hook, created, by = %access.actor.name, "webhook made");
    let word = if created { "created" } else { "updated" };
    Ok(Redirect::to(&format!("/admin/repos/{id}/connection?made={word}")).into_response())
}

/// Why the forge would not make the webhook, said plainly; neither the
/// token nor the secret appears.
fn hook_refusal(e: &PrError, forge: &Forge, path: &str, token: &str, secret: &str) -> String {
    let status = match e {
        PrError::GitHub { status, .. }
        | PrError::GitLab { status, .. }
        | PrError::Bitbucket { status, .. }
        | PrError::AzureDevOps { status, .. } => *status,
        _ => 0,
    };
    let said = match status {
        403 | 404 => format!(
            "the token may not manage the webhooks of `{path}`: it needs {}",
            forge.hook_right
        ),
        _ => refusal(e, &format!("the webhooks of `{path}`")),
    };
    masked(&said, &[token, secret])
}

/// What a forge's refusal means, said plainly. The forge's own words may
/// carry what it was sent: the caller masks the secrets ([`masked`]).
fn refusal(e: &PrError, what: &str) -> String {
    let (status, message) = match e {
        PrError::GitHub { status, message }
        | PrError::GitLab { status, message }
        | PrError::Bitbucket { status, message }
        | PrError::AzureDevOps { status, message } => (*status, message.as_str()),
        _ => (0, ""),
    };
    match status {
        401 => format!("the forge refused the token (wrong or expired) for {what}"),
        403 => format!("the token may not read {what}"),
        404 => format!("{what} is not there, or the token cannot see it"),
        0 => format!("the forge could not be reached for {what}: {e}"),
        _ => format!("the forge answered {status} for {what}: {message}"),
    }
}

async fn access(
    platform: ForkPlatform,
    api: &str,
    path: &str,
    token: &str,
) -> Result<RepoAccess, PrError> {
    match platform {
        ForkPlatform::GitHub => {
            let (owner, name) = path.split_once('/').unwrap_or((path, ""));
            GitHub::new(api, owner, name, token)?.access().await
        }
        ForkPlatform::GitLab => GitLab::new(api, path, token)?.access().await,
        ForkPlatform::Bitbucket => {
            let (workspace, name) = path.split_once('/').unwrap_or((path, ""));
            Bitbucket::new(api, workspace, name, token)?.access().await
        }
        ForkPlatform::BitbucketDataCenter => {
            let (project, name) = path.split_once('/').unwrap_or((path, ""));
            BitbucketDataCenter::new(api, project, name, token)?
                .access()
                .await
        }
        ForkPlatform::AzureDevOps => {
            let (project, name) = path.split_once('/').unwrap_or((path, ""));
            AzureDevOps::new(api, project, name, token)?.access().await
        }
    }
}

/// The repo's path on its forge, from its URL.
fn upstream_path(platform: ForkPlatform, url: &str) -> Option<String> {
    match platform {
        ForkPlatform::GitHub => owner_and_name(url).map(|(o, n)| format!("{o}/{n}")),
        ForkPlatform::GitLab => project_path(url).map(str::to_owned),
        ForkPlatform::Bitbucket => owner_and_name(url).map(|(o, n)| format!("{o}/{n}")),
        // `https://<host>/scm/<key>/<slug>.git`.
        ForkPlatform::BitbucketDataCenter => {
            owner_and_name(url).map(|(key, slug)| format!("{}/{slug}", key.to_ascii_uppercase()))
        }
        // `https://dev.azure.com/<org>/<project>/_git/<repo>`.
        ForkPlatform::AzureDevOps => {
            azure_project_and_repo(url).map(|(project, repo)| format!("{project}/{repo}"))
        }
    }
}

/// Lower case, without a trailing `/` or `.git`.
fn plain_url(url: &str) -> String {
    let lower = url.trim().to_ascii_lowercase();
    let bare = lower.trim_end_matches('/');
    bare.strip_suffix(".git").unwrap_or(bare).to_owned()
}

/// The checks against the forge's API, each said plainly. Every secret
/// and token read on the way is masked in what the rows say, here, once
/// (#880).
pub(super) async fn run_checks(store: &Store, admin: &RepoAdmin, repo: &Repo) -> Vec<CheckRow> {
    let Ok(file) = RepoFile::of(repo) else {
        return vec![fail("Repo", "its settings do not read as a repo file")];
    };
    let (fork, app) = match file.settings.connection(&repo.url) {
        Ok(c) => c,
        Err(e) => return vec![fail("Repo", e)],
    };
    let mut read = Vec::new();
    let mut rows = vec![if app.is_some() {
        check_app(store, admin, repo, &fork).await
    } else {
        check_fork_token(admin, &fork, &mut read).await
    }];
    rows.extend(check_comment_and_url(admin, repo, &fork, &mut read).await);
    let secrets: Vec<&str> = read.iter().map(String::as_str).collect();
    rows.into_iter()
        .map(|row| CheckRow {
            detail: masked(&row.detail, &secrets),
            ..row
        })
        .collect()
}

const FORK: &str = "Fork token";
const APP: &str = "GitHub App";
const COMMENT: &str = "Comment token";
const URL: &str = "Repo URL";

/// The app path: the instance has an App, installed where the repo's
/// branches go.
async fn check_app(
    store: &Store,
    admin: &RepoAdmin,
    repo: &Repo,
    fork: &aegis_lifecycle::ForkConfig,
) -> CheckRow {
    let full = fork.path();
    if admin.github_app.is_none() {
        return fail(APP, "the instance has no `[github_app]` in server.toml");
    }
    let state = match store.app_on_repo(&fork.owner, &fork.name).await {
        Ok(state) => state,
        Err(e) => {
            tracing::warn!(repo = %repo.slug, error = %e, "reading the app's installations");
            return skip(APP, "its installations could not be read");
        }
    };
    match state.as_ref().and_then(|s| s.refusal(&full)) {
        Some(why) => fail(APP, format!("{why}: no job runs until it is back")),
        None if state.is_none() => pass(
            APP,
            format!(
                "pushes `agent/*` to `{full}` with the app's tokens, minted per use; \
                 no installation event recorded yet"
            ),
        ),
        None => pass(
            APP,
            format!("installed: pushes `agent/*` to `{full}` with tokens minted per use"),
        ),
    }
}

/// The token path: the fork's token may push `agent/*` branches to it.
async fn check_fork_token(
    admin: &RepoAdmin,
    fork: &aegis_lifecycle::ForkConfig,
    read: &mut Vec<String>,
) -> CheckRow {
    let Some(secret) = token(admin, &fork.token_env).await else {
        return fail(
            FORK,
            format!("the secret store has no `{}`", fork.token_env),
        );
    };
    read.push(secret.clone());
    // A service principal's secret is exchanged for a token (#636).
    let exchanged = aegis_lifecycle::fork_token(fork, &secret);
    let t = match principal_token(exchanged, "the fork's service principal", read).await {
        Ok(t) => t,
        Err(why) => return fail(FORK, why),
    };
    let path = fork.path();
    match access(fork.platform, &fork.api, &path, &t).await {
        Err(e) => fail(FORK, refusal(&e, &format!("the fork `{path}`"))),
        Ok(a) if a.archived => fail(FORK, format!("the fork `{}` is archived", a.path)),
        Ok(a) if !a.push => fail(
            FORK,
            format!(
                "the token reads `{}` but may not push to it: \
                 give it write access to contents",
                a.path
            ),
        ),
        Ok(a) if !a.path.eq_ignore_ascii_case(&path) => fail(
            FORK,
            format!(
                "the fork is now `{}` (renamed or moved): change the repo's fork",
                a.path
            ),
        ),
        Ok(a) => pass(FORK, format!("may push `agent/*` branches to `{}`", a.path)),
    }
}

/// The token a secret gives: what `exchanged` made of it, itself when it
/// is no service principal's (#636, #643). The token is remembered in
/// `read`, to be masked.
async fn principal_token<E: std::fmt::Display>(
    exchanged: impl std::future::Future<Output = Result<String, E>>,
    whose: &str,
    read: &mut Vec<String>,
) -> Result<String, String> {
    match exchanged.await {
        Ok(token) => {
            read.push(token.clone());
            Ok(token)
        }
        Err(e) => Err(format!("no token for {whose}: {e}")),
    }
}

/// The forge's API root for the instance's comment token.
fn comment_api(admin: &RepoAdmin, platform: ForkPlatform) -> &str {
    match platform {
        ForkPlatform::GitHub => admin.github_api.as_str(),
        ForkPlatform::GitLab => admin.gitlab_api.as_str(),
        ForkPlatform::Bitbucket => admin.bitbucket_api.as_str(),
        ForkPlatform::BitbucketDataCenter => admin.bitbucket_dc_api.as_str(),
        ForkPlatform::AzureDevOps => admin.azure_devops_url.as_str(),
    }
}

/// The instance's comment token may comment on the repo's issues, and the
/// repo's URL is still where the forge has it: one read answers both.
async fn check_comment_and_url(
    admin: &RepoAdmin,
    repo: &Repo,
    fork: &aegis_lifecycle::ForkConfig,
    read: &mut Vec<String>,
) -> [CheckRow; 2] {
    let forge = forge_of(fork.platform);
    let api = comment_api(admin, fork.platform);
    if api.is_empty() {
        let env = match fork.platform {
            ForkPlatform::AzureDevOps => aegis_app::forge::AZURE_DEVOPS_URL_ENV,
            _ => aegis_app::forge::BITBUCKET_DC_API_ENV,
        };
        return [
            skip(COMMENT, format!("set `{env}` to ask the forge")),
            skip(URL, "the instance's API root is not set"),
        ];
    }
    let Some(path) = upstream_path(fork.platform, &repo.url) else {
        return [
            skip(COMMENT, "the repo's URL names no repository"),
            fail(
                URL,
                format!("`{}` is not a {} repository URL", repo.url, forge.name),
            ),
        ];
    };
    let Some(secret) = token(admin, forge.comment_token).await else {
        return [
            fail(
                COMMENT,
                format!("the secret store has no `{}`", forge.comment_token),
            ),
            skip(
                URL,
                format!("needs `{}` to ask the forge", forge.comment_token),
            ),
        ];
    };
    read.push(secret.clone());
    // A service principal's client secret is exchanged for a token (#643).
    let principal = aegis_app::forge::AzureServicePrincipal::from_env()
        .filter(|_| fork.platform == ForkPlatform::AzureDevOps);
    let t = match principal {
        None => secret,
        Some(principal) => {
            match principal_token(principal.token(&secret), "the service principal", read).await {
                Ok(t) => t,
                Err(why) => return [fail(COMMENT, why.clone()), fail(URL, why)],
            }
        }
    };
    let a = match access(fork.platform, api, &path, &t).await {
        Ok(a) => a,
        Err(e) => {
            let why = refusal(&e, &format!("`{path}`"));
            return [fail(COMMENT, why.clone()), fail(URL, why)];
        }
    };
    // Bitbucket's token comments on PRs, never on issues (#634).
    let issues = a.issues_enabled
        || matches!(
            fork.platform,
            ForkPlatform::Bitbucket | ForkPlatform::BitbucketDataCenter | ForkPlatform::AzureDevOps
        );
    let comment = if !issues {
        fail(COMMENT, format!("`{}` has its issues turned off", a.path))
    } else if !a.comment {
        fail(
            COMMENT,
            format!("the token may not comment on the issues of `{}`", a.path),
        )
    } else {
        pass(
            COMMENT,
            format!("may comment on the issues of `{}`", a.path),
        )
    };
    let same = a.path.eq_ignore_ascii_case(&path) && plain_url(&a.web_url) == plain_url(&repo.url);
    let url = if same {
        pass(
            URL,
            format!("`{}` is the repository on the forge", repo.url),
        )
    } else {
        fail(
            URL,
            format!(
                "the forge names it `{}` now (renamed or moved): \
                 change the repo's URL to `{}`",
                a.path, a.web_url
            ),
        )
    };
    [comment, url]
}

//! Sign-in, roles and who may do what (ADR 0003 §5, #29).
//!
//! - People sign in to the dashboard through the company SSO (OIDC, in
//!   [`oidc`]); the session lives in Postgres, the cookie holds only its
//!   token. Every form carries the session's CSRF token.
//! - Services (connectors, CI) call `/api/v1` with a bearer token
//!   ([`api`]), rate limited per service; requests without a live token
//!   are limited per client address before any database query.
//! - An admin may do everything; otherwise a user has one role per repo:
//!   viewer, reviewer (also fills reviews), maintainer (also creates,
//!   cancels and retries jobs). Someone without a role in a repo does not
//!   see it at all. Roles and tokens are given with `aegis-server grant`
//!   and `aegis-server token` ([`cli`]).
//! - Webhooks keep their signatures (#25) and need neither.

pub mod api;
pub mod cli;
pub mod oidc;
mod sign;

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use aegis_secrets::{Secret, Secrets};
use aegis_store::{
    Actor, ActorKind, RepoId, RepoRole, Store, StoreError, TenantId, TokenHash, User,
};
use sha2::{Digest, Sha256};

use crate::config::AuthSection;
pub use api::RateLimiter;
pub use sign::Signer;

/// The session cookie. `__Host-`: only over HTTPS (or loopback), only for
/// this host, path `/`.
pub const SESSION_COOKIE: &str = "__Host-aegis_session";
/// The form field, and the htmx header, that carry the CSRF token.
pub const CSRF_FIELD: &str = "_csrf";
pub const CSRF_HEADER: &str = "x-csrf-token";

/// The secrets of sign-in, in the secret store (#30) like every other.
/// Signs the review form's `opened_at` and the sign-in state.
pub const SESSION_KEY: &str = "AEGIS_SESSION_KEY";
/// The dashboard's OIDC client secret; needed with `[auth.oidc]`.
pub const OIDC_CLIENT_SECRET: &str = "AEGIS_OIDC_CLIENT_SECRET";
pub const MIN_SESSION_KEY_LEN: usize = 32;

/// Reads the secrets of sign-in now, as the API starts: the session key,
/// and the OIDC client secret with `[auth.oidc]`. Fails naming each one
/// missing, never a value. Both are then read again with the others when
/// they rotate.
pub async fn load_at_start(secrets: &Secrets, config: &AuthSection) -> Result<(), String> {
    let mut names = vec![SESSION_KEY];
    if config.oidc.is_some() {
        names.push(OIDC_CLIENT_SECRET);
    }
    secrets.require(&names).await.map_err(|e| e.to_string())?;
    session_key(secrets).map(drop)
}

/// The session key as last read, if it is long enough.
fn session_key(secrets: &Secrets) -> Result<Secret, String> {
    let key = secrets
        .get(SESSION_KEY)
        .ok_or_else(|| format!("{SESSION_KEY}: not loaded"))?;
    if key.expose().len() < MIN_SESSION_KEY_LEN {
        return Err(format!(
            "{SESSION_KEY}: at least {MIN_SESSION_KEY_LEN} bytes"
        ));
    }
    Ok(key)
}

/// A fresh random token as hex: session tokens, CSRF tokens, API tokens.
pub fn random_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// What the store keeps of a token.
pub fn token_hash(token: &str) -> TokenHash {
    Sha256::digest(token.as_bytes()).into()
}

/// Sign-in and the checks every request goes through; cheap to clone.
#[derive(Clone)]
pub struct Auth {
    inner: Arc<Inner>,
    /// The pages' language when neither the cookie nor the browser names
    /// one of ours: `[web] default_locale` (#590).
    default_locale: aegis_pr::Locale,
}

struct Inner {
    store: Store,
    config: AuthSection,
    signer: Signer,
    oidc: Option<oidc::Oidc>,
    limiter: RateLimiter,
    failures: RateLimiter<IpAddr>,
}

impl Auth {
    /// `secrets` must hold the session key ([`load_at_start`]).
    pub fn new(store: Store, config: AuthSection, secrets: Secrets) -> Result<Self, String> {
        let signer = Signer::from_secrets(secrets.clone())?;
        let oidc = config
            .oidc
            .as_ref()
            .map(|o| oidc::Oidc::new(o, &config, secrets))
            .transpose()?;
        let limiter = RateLimiter::per_minute("service", config.api_requests_per_minute);
        let failures = RateLimiter::per_minute("client", config.api_failures_per_minute);
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                signer,
                oidc,
                limiter,
                failures,
                config,
            }),
            default_locale: aegis_pr::Locale::default(),
        })
    }

    /// The same, its pages in `locale` by default (#590).
    pub fn with_default_locale(self, locale: aegis_pr::Locale) -> Self {
        Self {
            default_locale: locale,
            ..self
        }
    }

    pub fn default_locale(&self) -> aegis_pr::Locale {
        self.default_locale
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    pub fn signer(&self) -> &Signer {
        &self.inner.signer
    }

    pub fn oidc(&self) -> Option<&oidc::Oidc> {
        self.inner.oidc.as_ref()
    }

    pub fn limiter(&self) -> &RateLimiter {
        &self.inner.limiter
    }

    /// Requests without a live token, per client address.
    pub fn failure_limiter(&self) -> &RateLimiter<IpAddr> {
        &self.inner.failures
    }

    pub fn trusted_proxies(&self) -> u8 {
        self.inner.config.trusted_proxies
    }

    pub fn session_ttl(&self) -> Duration {
        Duration::from_secs(u64::from(self.inner.config.session_hours) * 3600)
    }

    /// Where people reach the server (`[auth] public_url`), without a
    /// trailing `/`; empty when unset.
    pub fn public_url(&self) -> String {
        self.inner
            .config
            .public_url
            .as_ref()
            .map_or(String::new(), |u| {
                u.as_str().trim_end_matches('/').to_owned()
            })
    }

    /// Whether pages answer to `host` (a `Host` header without its port):
    /// loopback, or the host of `public_url`. This also stops DNS
    /// rebinding.
    pub fn serves_host(&self, host: &str) -> bool {
        matches!(host, "localhost" | "127.0.0.1" | "::1")
            || self
                .inner
                .config
                .public_url
                .as_ref()
                .and_then(|u| u.host_str())
                .is_some_and(|h| h.eq_ignore_ascii_case(host))
    }
}

/// Who is asking and what they may do.
#[derive(Debug, Clone)]
pub struct Access {
    pub actor: Actor,
    admin: bool,
    roles: BTreeMap<RepoId, RepoRole>,
    /// The repos of the tenants this one administers (#525): every right
    /// in them, roles, pauses and budgets included; none elsewhere.
    tenant_repos: std::collections::BTreeSet<RepoId>,
    /// The tenants this one may act in (#847): those it administers and
    /// those of the repos it has a role in. Postgres holds its requests
    /// to them.
    tenants: Vec<TenantId>,
}

impl Access {
    /// `user`'s roles, read now: a role taken away counts at once.
    pub async fn load(store: &Store, user: &User, kind: ActorKind) -> Result<Self, StoreError> {
        let (roles, tenant_repos, tenants) = if user.is_admin {
            (BTreeMap::new(), Default::default(), Vec::new())
        } else {
            let administered = store.tenants_administered(user.id).await?;
            let tenant_repos = match administered.is_empty() {
                true => Default::default(),
                false => store
                    .repos_of_tenants(&administered)
                    .await?
                    .into_iter()
                    .collect(),
            };
            let roles: BTreeMap<RepoId, RepoRole> =
                store.repo_roles(user.id).await?.into_iter().collect();
            let role_repos: Vec<RepoId> = roles.keys().copied().collect();
            let mut tenants = store.tenants_of_repos(&role_repos).await?;
            tenants.extend(administered);
            tenants.sort();
            tenants.dedup();
            (roles, tenant_repos, tenants)
        };
        Ok(Self {
            actor: Actor::user(user, kind),
            admin: user.is_admin,
            roles,
            tenant_repos,
            tenants,
        })
    }

    /// Whether this administers `repo`: the platform's admin, or an admin
    /// of its tenant (#525).
    pub fn administers(&self, repo: RepoId) -> bool {
        self.admin || self.tenant_repos.contains(&repo)
    }

    /// Whether this administers any repo, as a tenant's admin or the
    /// platform's: the repos' admin pages are for them.
    pub fn administers_any(&self) -> bool {
        self.admin || !self.tenant_repos.is_empty()
    }

    pub fn is_admin(&self) -> bool {
        self.admin
    }

    /// The tenants Postgres holds this one's queries to (#847); `None`
    /// for the platform's admin, who sees every tenant.
    pub fn tenants(&self) -> Option<&[TenantId]> {
        (!self.admin).then_some(self.tenants.as_slice())
    }

    /// `store`, held to [`Access::tenants`]; the platform's own for its
    /// admin (#849).
    pub fn store(&self, store: &Store) -> Store {
        match self.tenants() {
            Some(tenants) => store.for_tenants(tenants),
            None => store.system(),
        }
    }

    /// Whether this may do in `repo` what `needed` allows.
    pub fn can(&self, repo: RepoId, needed: RepoRole) -> bool {
        self.administers(repo) || self.roles.get(&repo).is_some_and(|r| r.includes(needed))
    }

    /// This one's role in `repo`, as the client shows it (#231):
    /// `admin`, `maintainer`, `reviewer`, `viewer`, or none.
    pub fn role_name(&self, repo: RepoId) -> Option<&'static str> {
        if self.administers(repo) {
            return Some("admin");
        }
        self.roles.get(&repo).map(|r| r.as_str())
    }

    /// The repos this may see; `None`: every repo.
    pub fn visible(&self) -> Option<Vec<RepoId>> {
        (!self.admin).then(|| {
            self.roles
                .keys()
                .chain(&self.tenant_repos)
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        })
    }
}

/// The store a request works with (#847): held by Postgres to the
/// tenants of its [`Access`], so a query that forgot its `WHERE
/// tenant_id` still cannot reach another tenant's rows. For a handler
/// behind the sign-in layers, which put the `Access` there.
pub struct TenantStore(pub Store);

impl axum::extract::FromRequestParts<Store> for TenantStore {
    type Rejection = axum::http::StatusCode;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        store: &Store,
    ) -> Result<Self, Self::Rejection> {
        match parts.extensions.get::<Access>() {
            Some(access) => Ok(Self(access.store(store))),
            None => {
                // A route given this extractor without the sign-in layer.
                tracing::error!(path = %parts.uri.path(), "no Access for a tenant's store");
                Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_store::{UserId, UserKind};

    fn access(admin: bool, roles: &[(i64, RepoRole)]) -> Access {
        Access {
            actor: Actor::user(
                &User {
                    id: UserId(1),
                    kind: UserKind::Person,
                    name: "a@x.test".into(),
                    is_admin: admin,
                },
                ActorKind::User,
            ),
            admin,
            roles: roles.iter().map(|(r, role)| (RepoId(*r), *role)).collect(),
            tenant_repos: Default::default(),
            tenants: Vec::new(),
        }
    }

    #[test]
    fn a_tenant_admin_has_every_right_in_its_repos_only() {
        let a = Access {
            tenant_repos: [RepoId(3), RepoId(4)].into(),
            ..access(false, &[(1, RepoRole::Viewer)])
        };
        assert!(a.administers(RepoId(3)) && a.administers_any());
        assert!(a.can(RepoId(4), RepoRole::Maintainer));
        assert!(!a.administers(RepoId(1)) && !a.can(RepoId(1), RepoRole::Reviewer));
        assert!(!a.can(RepoId(9), RepoRole::Viewer));
        assert!(!a.is_admin(), "not the platform's admin");
        assert_eq!(a.role_name(RepoId(3)), Some("admin"));
        assert_eq!(a.visible(), Some(vec![RepoId(1), RepoId(3), RepoId(4)]));
    }

    #[test]
    fn roles_include_those_below_and_only_in_their_repo() {
        let a = access(false, &[(1, RepoRole::Reviewer)]);
        assert!(a.can(RepoId(1), RepoRole::Viewer));
        assert!(a.can(RepoId(1), RepoRole::Reviewer));
        assert!(!a.can(RepoId(1), RepoRole::Maintainer));
        assert!(!a.can(RepoId(2), RepoRole::Viewer));
        assert_eq!(a.visible(), Some(vec![RepoId(1)]));
        let admin = access(true, &[]);
        assert!(admin.can(RepoId(9), RepoRole::Maintainer));
        assert_eq!(admin.visible(), None);
    }

    #[test]
    fn tokens_are_random_and_stored_hashed() {
        let (a, b) = (random_token().unwrap(), random_token().unwrap());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert_ne!(token_hash(&a), token_hash(&b));
        assert_eq!(token_hash(&a), token_hash(&a));
    }
}

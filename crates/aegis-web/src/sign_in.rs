//! The sign-in pages (#29, #831): `/auth/login`, `/auth/callback`,
//! `/auth/logout` and `/auth/signed-out`, through the SSO client of
//! [`aegis_app::auth::oidc`].

use crate::auth::TenantStore;
use aegis_app::auth::oidc::{
    LOGIN_COOKIE, LOGIN_TTL_S, clear_cookie, cookie, cookie_value, local_path, send,
};
use aegis_app::auth::{Access, Auth, SESSION_COOKIE, random_token, token_hash};
use aegis_store::{ActorKind, PendingLogin};
use askama::Template;
use axum::Extension;
use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use openidconnect::core::CoreAuthenticationFlow;
use openidconnect::{
    AuthorizationCode, CsrfToken, Nonce, PkceCodeChallenge, PkceCodeVerifier, Scope, TokenResponse,
};
use serde::Deserialize;
use subtle::ConstantTimeEq;

use crate::{SessionToken, WebError};

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage<'a> {
    message: &'a str,
    retry: bool,
}

fn login_page(status: StatusCode, message: &'static str, retry: bool) -> Response {
    let message = crate::t(message);
    match (LoginPage { message, retry }).render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(_) => (status, message.to_owned()).into_response(),
    }
}

fn internal(what: &str, e: impl std::fmt::Display) -> Response {
    tracing::error!(error = %e, "sign-in: {what}");
    login_page(
        StatusCode::BAD_GATEWAY,
        "Could not sign in via SSO; try again later.",
        true,
    )
}

#[derive(Debug, Deserialize)]
pub struct LoginQuery {
    next: Option<String>,
}

pub async fn login(Extension(auth): Extension<Auth>, Query(q): Query<LoginQuery>) -> Response {
    let Some(oidc) = auth.oidc() else {
        return login_page(
            StatusCode::SERVICE_UNAVAILABLE,
            "SSO is not configured ([auth.oidc] in server.toml); cannot sign in.",
            false,
        );
    };
    let client = match oidc.metadata(false).await {
        Ok(m) => oidc.client(m),
        Err(e) => return internal("discovery", e),
    };
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state, nonce) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scope(Scope::new("email".into()))
        .add_scope(Scope::new("profile".into()))
        .set_pkce_challenge(challenge)
        .url();
    let pending = PendingLogin {
        state: state.secret().clone(),
        nonce: nonce.secret().clone(),
        verifier: verifier.secret().clone(),
        next: local_path(q.next.as_deref()),
    };
    let Ok(id) = random_token() else {
        return internal("state", "no randomness");
    };
    let expires = time::OffsetDateTime::now_utc() + time::Duration::seconds(LOGIN_TTL_S);
    if let Err(e) = auth
        .store()
        .start_login(&token_hash(&id), &pending, expires)
        .await
    {
        return internal("state", e);
    }
    let mut response = Redirect::to(url.as_str()).into_response();
    if let Some(c) = cookie(LOGIN_COOKIE, &id, LOGIN_TTL_S) {
        response.headers_mut().insert(header::SET_COOKIE, c);
    }
    response
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

fn refused(message: &'static str) -> Response {
    login_page(StatusCode::FORBIDDEN, message, true)
}

/// Whatever the outcome, the pending sign-in is spent.
pub async fn callback(
    Extension(auth): Extension<Auth>,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let mut response = finish_sign_in(&auth, &headers, q).await;
    if let Some(c) = clear_cookie(LOGIN_COOKIE) {
        response.headers_mut().append(header::SET_COOKIE, c);
    }
    response
}

async fn finish_sign_in(auth: &Auth, headers: &HeaderMap, q: CallbackQuery) -> Response {
    let Some(oidc) = auth.oidc() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Taken before anything else, so even a refused callback spends it.
    let pending = match cookie_value(headers, LOGIN_COOKIE) {
        Some(id) => match auth.store().take_login(&token_hash(id)).await {
            Ok(p) => p,
            Err(e) => return internal("state", e),
        },
        None => None,
    };
    if q.error.is_some() {
        return refused("SSO refused sign-in.");
    }
    let (Some(pending), Some(code), Some(state)) = (pending, q.code, q.state) else {
        return refused("Login session expired or invalid.");
    };
    if !bool::from(state.as_bytes().ct_eq(pending.state.as_bytes())) {
        return refused("Login session mismatch.");
    }
    let client = match oidc.metadata(false).await {
        Ok(m) => oidc.client(m),
        Err(e) => return internal("discovery", e),
    };
    let request = match client.exchange_code(AuthorizationCode::new(code)) {
        Ok(r) => r,
        Err(e) => return internal("no token endpoint", e),
    };
    let token = match request
        .set_pkce_verifier(PkceCodeVerifier::new(pending.verifier))
        .request_async(&|r| send(oidc.http().clone(), r))
        .await
    {
        Ok(t) => t,
        Err(e) => return internal("code exchange", e),
    };
    let Some(id_token) = token.id_token() else {
        return internal("code exchange", "no ID token");
    };
    let nonce = Nonce::new(pending.nonce);
    let mut claims = id_token.claims(&client.id_token_verifier(), &nonce);
    if claims.is_err() {
        // Perhaps signed with a key newer than those kept.
        if let Ok(m) = oidc.metadata(true).await {
            claims = id_token.claims(&oidc.client(m).id_token_verifier(), &nonce);
        }
    }
    let claims = match claims {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "sign-in: ID token refused");
            return refused("SSO returned invalid credentials.");
        }
    };
    let Some(email) = claims.email() else {
        return refused("SSO account has no email.");
    };
    // Only an e-mail the SSO says it verified may take over roles granted
    // by e-mail before the first sign-in.
    let verified = claims.email_verified() == Some(true);
    let signed_in = auth
        .store()
        .sign_in(claims.subject().as_str(), email.as_str(), verified)
        .await;
    let user = match signed_in {
        Ok(user) => user,
        Err(aegis_store::StoreError::Conflict(e)) => {
            tracing::warn!(error = %e, "sign-in: e-mail taken");
            return refused(
                "This email is already associated with another account, or SSO has not verified it.",
            );
        }
        Err(e) => return internal("user", e),
    };
    start_session(auth, &user, &pending.next).await
}

/// A new session for `user`, then on to `next`.
async fn start_session(auth: &Auth, user: &aegis_store::User, next: &str) -> Response {
    let (Ok(token), Ok(csrf)) = (random_token(), random_token()) else {
        return internal("session", "no randomness");
    };
    let ttl = auth.session_ttl();
    let expires = time::OffsetDateTime::now_utc()
        + time::Duration::try_from(ttl).unwrap_or(time::Duration::hours(12));
    if let Err(e) = auth
        .store()
        .start_session(user, &token_hash(&token), &csrf, expires)
        .await
    {
        return internal("session", e);
    }
    tracing::info!(user = %user.name, "signed in");
    let mut response = Redirect::to(next).into_response();
    let headers = response.headers_mut();
    let max_age = i64::try_from(ttl.as_secs()).unwrap_or(i64::MAX);
    if let Some(c) = cookie(SESSION_COOKIE, &token, max_age) {
        headers.append(header::SET_COOKIE, c);
    }
    response
}

/// Ends the session; the guard has checked it and its CSRF token.
pub async fn logout(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    Extension(SessionToken(token)): Extension<SessionToken>,
) -> Result<Response, WebError> {
    debug_assert_eq!(access.actor.kind, ActorKind::User);
    store.end_session(&token, &access.actor).await?;
    let mut response = Redirect::to("/auth/signed-out").into_response();
    if let Some(c) = clear_cookie(SESSION_COOKIE) {
        response.headers_mut().insert(header::SET_COOKIE, c);
    }
    Ok(response)
}

pub async fn signed_out() -> Response {
    login_page(StatusCode::OK, "Signed out.", true)
}

#[cfg(test)]
mod tests {
    /// What the sign-in page can say (#797), each in its language.
    const MESSAGES: [&str; 9] = [
        "Could not sign in via SSO; try again later.",
        "SSO is not configured ([auth.oidc] in server.toml); cannot sign in.",
        "SSO refused sign-in.",
        "Login session expired or invalid.",
        "Login session mismatch.",
        "SSO returned invalid credentials.",
        "SSO account has no email.",
        "This email is already associated with another account, or SSO has not verified it.",
        "Signed out.",
    ];

    #[test]
    fn every_sign_in_message_is_listed_and_translated() {
        let src = include_str!("sign_in.rs");
        let src = &src[..src.find("#[cfg(test)]").unwrap()];
        for opener in ["refused(", "login_page("] {
            let mut rest = src;
            while let Some(at) = rest.find(opener) {
                rest = &rest[at + opener.len()..];
                let call = &rest[..rest.find(';').unwrap_or(rest.len())];
                if let Some(q) = call.find('"') {
                    let text = &call[q + 1..];
                    if let Some(end) = text.find('"') {
                        let text = &text[..end];
                        assert!(MESSAGES.contains(&text), "{text:?} is not in MESSAGES");
                    }
                }
            }
        }
        for en in MESSAGES {
            for l in [aegis_pr::Locale::Ja, aegis_pr::Locale::Vi] {
                assert!(
                    crate::i18n::translate(l, en).is_some(),
                    "{}: {en:?}",
                    l.as_str()
                );
            }
        }
    }
}

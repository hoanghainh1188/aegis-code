//! Signing in through the company SSO: OpenID Connect, authorization code
//! with PKCE (`openidconnect`). The SSO client and the cookies are here;
//! the `/auth/*` pages that use them are `aegis_web::sign_in` (#831).
//!
//! `/auth/login` sends the browser to the SSO with a fresh state, nonce
//! and PKCE verifier, kept in Postgres until it comes back; the browser
//! holds only a random id in a short `HttpOnly` cookie (#174), and the
//! callback takes the row, so it serves once. `/auth/callback` checks the
//! state, trades the code
//! for an ID token, checks the token (signature by the SSO's keys, issuer,
//! audience, nonce, expiry), then opens a session in Postgres. The
//! provider's discovery and keys are read at the first sign-in and kept,
//! and read again when an ID token's signature does not match them (the
//! SSO rotated its keys).

use std::time::Duration;

use aegis_secrets::Secrets;

use axum::http::{HeaderMap, HeaderValue, header};
use openidconnect::core::{CoreClient, CoreProviderMetadata};
use openidconnect::{
    ClientId, ClientSecret, EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpRequest,
    HttpResponse, IssuerUrl, RedirectUrl,
};
use tokio::sync::RwLock;

use super::OIDC_CLIENT_SECRET;
#[cfg(test)]
use super::SESSION_COOKIE;
use crate::config::{AuthSection, OidcSection};

pub const LOGIN_COOKIE: &str = "__Host-aegis_login";
/// From `/auth/login` to `/auth/callback`.
pub const LOGIN_TTL_S: i64 = 600;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_NEXT_LEN: usize = 512;

/// The SSO this server signs people in with.
pub struct Oidc {
    issuer: IssuerUrl,
    client_id: ClientId,
    /// Holds the client secret, read at each sign-in so it may rotate.
    secrets: Secrets,
    redirect: RedirectUrl,
    http: reqwest::Client,
    metadata: RwLock<Option<CoreProviderMetadata>>,
}

impl Oidc {
    pub fn new(oidc: &OidcSection, auth: &AuthSection, secrets: Secrets) -> Result<Self, String> {
        let issuer =
            IssuerUrl::new(oidc.issuer.clone()).map_err(|e| format!("auth.oidc.issuer: {e}"))?;
        let public = auth
            .public_url
            .as_ref()
            .ok_or("auth: oidc needs public_url")?;
        let redirect = public
            .join("/auth/callback")
            .map_err(|e| format!("auth.public_url: {e}"))?;
        // No redirects: the SSO's endpoints are taken as discovered.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|e| format!("auth.oidc: HTTP client: {e}"))?;
        Ok(Self {
            issuer,
            client_id: ClientId::new(oidc.client_id.clone()),
            secrets,
            redirect: RedirectUrl::from_url(redirect),
            http,
            metadata: RwLock::new(None),
        })
    }

    /// The HTTP client its requests go through.
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// The provider's metadata and keys: kept, or read anew when `fresh`.
    pub async fn metadata(&self, fresh: bool) -> Result<CoreProviderMetadata, String> {
        if !fresh && let Some(kept) = self.metadata.read().await.as_ref() {
            return Ok(kept.clone());
        }
        let found = CoreProviderMetadata::discover_async(self.issuer.clone(), &|r| {
            send(self.http.clone(), r)
        })
        .await
        .map_err(|e| format!("discovery: {e}"))?;
        *self.metadata.write().await = Some(found.clone());
        Ok(found)
    }

    pub fn client(&self, metadata: CoreProviderMetadata) -> SsoClient {
        let secret = self
            .secrets
            .get(OIDC_CLIENT_SECRET)
            .map(|s| ClientSecret::new(s.expose().to_owned()));
        CoreClient::from_provider_metadata(metadata, self.client_id.clone(), secret)
            .set_redirect_uri(self.redirect.clone())
    }
}

pub type SsoClient = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

/// `openidconnect`'s HTTP through the workspace's `reqwest`.
pub async fn send(
    http: reqwest::Client,
    request: HttpRequest,
) -> Result<HttpResponse, reqwest::Error> {
    let (parts, body) = request.into_parts();
    let response = http
        .request(parts.method, parts.uri.to_string())
        .headers(parts.headers)
        .body(body)
        .send()
        .await?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.bytes().await?.to_vec();
    let mut out = HttpResponse::new(body);
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    Ok(out)
}

pub fn cookie(name: &str, value: &str, max_age_s: i64) -> Option<HeaderValue> {
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={max_age_s}"
    ))
    .ok()
}

pub fn clear_cookie(name: &str) -> Option<HeaderValue> {
    cookie(name, "", 0)
}

/// The value of cookie `name` in the request.
pub fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(k, v)| (k == name).then_some(v))
}

/// A path on this site, or `/`: never another site to send people to.
pub fn local_path(next: Option<&str>) -> String {
    match next {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.contains('\\')
                && p.len() <= MAX_NEXT_LEN
                && !p.chars().any(char::is_control) =>
        {
            p.to_owned()
        }
        _ => "/".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_paths_are_followed_after_sign_in() {
        assert_eq!(
            local_path(Some("/jobs?status=failed")),
            "/jobs?status=failed"
        );
        for bad in [
            "https://evil.test/",
            "//evil.test",
            "/\\evil.test",
            "jobs",
            "/a\nb",
        ] {
            assert_eq!(local_path(Some(bad)), "/", "{bad}");
        }
        assert_eq!(local_path(None), "/");
    }

    #[test]
    fn cookies_are_read_by_name() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("a=1; __Host-aegis_session=t"),
        );
        headers.append(header::COOKIE, HeaderValue::from_static("b=2"));
        assert_eq!(cookie_value(&headers, SESSION_COOKIE), Some("t"));
        assert_eq!(cookie_value(&headers, "b"), Some("2"));
        assert_eq!(cookie_value(&headers, "c"), None);
        let set = cookie(SESSION_COOKIE, "t", 60).unwrap();
        let set = set.to_str().unwrap();
        for part in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
            assert!(set.contains(part), "{set}");
        }
    }
}

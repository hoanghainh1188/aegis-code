//! The sections of `config/server.toml` the API and the pages share
//! (#831): sign-in and the GitHub App. The rest of the file is read by
//! `aegis_server::config`, which re-exports these.

use openidconnect::url::Url;
use serde::{Deserialize, Deserializer};

/// `[github_app]` (ADR 0017 §3): the app's id, its API root, and the names
/// of its secrets in the store; never a secret itself.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GithubAppSection {
    /// The app's id, or its client id (GitHub's preferred JWT issuer):
    /// exactly one.
    #[serde(default)]
    pub app_id: Option<u64>,
    #[serde(default)]
    pub client_id: Option<String>,
    /// The API root; GitHub Enterprise Server's `https://<host>/api/v3`.
    #[serde(default = "default_github_api")]
    pub api: String,
    #[serde(default = "default_app_key_env")]
    pub private_key_env: String,
    #[serde(default = "default_app_webhook_env")]
    pub webhook_secret_env: String,
}

fn default_github_api() -> String {
    "https://api.github.com".into()
}

fn default_app_key_env() -> String {
    "AEGIS_GITHUB_APP_PRIVATE_KEY".into()
}

fn default_app_webhook_env() -> String {
    "AEGIS_GITHUB_APP_WEBHOOK_SECRET".into()
}

impl GithubAppSection {
    /// The JWT's issuer: the app id or the client id.
    pub fn issuer(&self) -> Result<String, String> {
        match (&self.app_id, &self.client_id) {
            (Some(id), None) => Ok(id.to_string()),
            (None, Some(id)) if !id.trim().is_empty() => Ok(id.trim().to_owned()),
            (None, Some(_)) => Err("github_app: client_id is empty".into()),
            (Some(_), Some(_)) => Err("github_app: name app_id or client_id, not both".into()),
            (None, None) => Err("github_app: needs app_id or client_id".into()),
        }
    }
}

/// Sign-in (#29). The dashboard needs `oidc`; the API needs only tokens.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthSection {
    /// Where people open the dashboard, `https://aegis.example.com`. Pages
    /// answer to its host and to loopback only; the SSO sends people back
    /// to `<public_url>/auth/callback`.
    #[serde(default, deserialize_with = "url")]
    pub public_url: Option<Url>,
    #[serde(default = "default_session_hours")]
    pub session_hours: u32,
    /// Per service token, per API process.
    #[serde(default = "default_api_requests_per_minute")]
    pub api_requests_per_minute: u32,
    /// Requests to the API without a live token, per client address, per
    /// API process; past it the address is refused before any database
    /// query (#173).
    #[serde(default = "default_api_failures_per_minute")]
    pub api_failures_per_minute: u32,
    /// How many proxies in front of the API append to `X-Forwarded-For`:
    /// 1 behind the ALB of `deploy/tofu`. The client's address is the one
    /// the outermost of them saw; 0 takes the TCP peer and ignores the
    /// header, which anyone can write.
    #[serde(default)]
    pub trusted_proxies: u8,
    #[serde(default)]
    pub oidc: Option<OidcSection>,
}

impl Default for AuthSection {
    fn default() -> Self {
        toml::from_str("").expect("every field has a default")
    }
}

/// The company SSO. Its client secret is `AEGIS_OIDC_CLIENT_SECRET`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcSection {
    /// `https://login.example.com/realms/acme`: discovery is read from
    /// `<issuer>/.well-known/openid-configuration`.
    pub issuer: String,
    pub client_id: String,
}

fn url<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Url>, D::Error> {
    let text = String::deserialize(d)?;
    let url = Url::parse(&text).map_err(serde::de::Error::custom)?;
    if url.host_str().is_none() || url.path() != "/" || url.query().is_some() {
        return Err(serde::de::Error::custom(format!(
            "`{text}`: a scheme and a host, no path"
        )));
    }
    // The session cookie is `Secure`: browsers keep it over HTTPS only,
    // and over plain HTTP on loopback.
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !loopback {
        return Err(serde::de::Error::custom(format!(
            "`{text}`: https, unless on loopback"
        )));
    }
    Ok(Some(url))
}

fn default_session_hours() -> u32 {
    12
}

fn default_api_requests_per_minute() -> u32 {
    120
}

fn default_api_failures_per_minute() -> u32 {
    20
}

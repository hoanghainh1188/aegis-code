//! What sets each forge's webhook apart, and the one way a delivery goes
//! once its forge is known (#879): the body read up to the limit, the
//! sender verified with the forge's secret, the delivery ID and event read,
//! a ping answered, any other event parsed by the forge's parser and
//! delivered, and the delivery recorded. GitHub adds its App's
//! installation events ([`super::installation`]); Azure DevOps names its
//! delivery and event in the body, so it has its own way in and shares the
//! rest ([`answer_event`]).

use aegis_store::WebhookSource;
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::events::{self, Skip, Wanted};
use super::{
    AZURE_DEVOPS_SECRET_ENV, BITBUCKET_DC_SECRET_ENV, BITBUCKET_SECRET_ENV, DeliveryMeta,
    GITHUB_SECRET_ENV, GITLAB_TOKEN_ENV, Handled, Hooks, Refusal, Via, admit, answer, deliver,
    read, verify,
};

/// What a forge's events are, once it is known who sent them.
pub(super) struct Events {
    pub source: WebhookSource,
    /// The event the forge sends to test the webhook, answered `pong`;
    /// `None` when it sends none.
    pub ping: Option<&'static str>,
    /// What a delivery of `event` asks for.
    pub parse: fn(event: &str, body: &[u8], hooks: &Hooks) -> Result<Wanted, Skip>,
}

/// The secrets a delivery may verify with, each by its name and with the
/// path it says the delivery came by.
type SecretsNamed<'h> = Vec<(&'h str, Option<Via>)>;

/// A forge whose deliveries name their ID and event in headers.
pub(super) struct Forge {
    pub events: Events,
    /// The header of the delivery's ID, also logged when its body is too
    /// large.
    pub id_header: &'static str,
    pub event_header: &'static str,
    /// The header that proves the sender: a signature of the body, or a
    /// token.
    pub proof_header: &'static str,
    /// Whether `proof` verifies `body` with `secret`.
    pub verify: fn(secret: &[u8], body: &[u8], proof: Option<&str>) -> bool,
    /// The secrets a delivery may verify with, each with the path it says
    /// the delivery came by (GitHub's repo webhook or its App).
    pub secrets: for<'h> fn(hooks: &'h Hooks) -> SecretsNamed<'h>,
}

/// Bitbucket's and GitHub's signature of the body (`sha256=<hex>`).
fn hub_signature(secret: &[u8], body: &[u8], proof: Option<&str>) -> bool {
    verify::github(secret, body, proof)
}

pub(super) const GITHUB: Forge = Forge {
    events: Events {
        source: WebhookSource::Github,
        // Sent by GitHub when the webhook is made (#331).
        ping: Some("ping"),
        parse: |event, body, hooks| events::github(event, body, &hooks.config.label),
    },
    id_header: "x-github-delivery",
    event_header: "x-github-event",
    proof_header: "x-hub-signature-256",
    verify: hub_signature,
    secrets: |hooks| {
        let mut named = vec![(GITHUB_SECRET_ENV, Some(Via::RepoWebhook))];
        if let Some(app) = &hooks.config.app {
            named.push((app.webhook_secret_env(), Some(Via::App)));
        }
        named
    },
};

pub(super) const GITLAB: Forge = Forge {
    events: Events {
        source: WebhookSource::Gitlab,
        ping: None,
        parse: |event, body, hooks| events::gitlab(event, body, &hooks.config.label),
    },
    id_header: "x-gitlab-event-uuid",
    event_header: "x-gitlab-event",
    proof_header: "x-gitlab-token",
    verify: |secret, _, token| verify::gitlab(secret, token),
    secrets: |_| vec![(GITLAB_TOKEN_ENV, None)],
};

pub(super) const BITBUCKET: Forge = Forge {
    events: Events {
        source: WebhookSource::Bitbucket,
        // Sent by Bitbucket's "Test connection".
        ping: Some("diagnostics:ping"),
        parse: |event, body, _| events::bitbucket(event, body),
    },
    id_header: "x-request-uuid",
    event_header: "x-event-key",
    proof_header: "x-hub-signature",
    verify: hub_signature,
    secrets: |_| vec![(BITBUCKET_SECRET_ENV, None)],
};

pub(super) const BITBUCKET_DC: Forge = Forge {
    events: Events {
        source: WebhookSource::BitbucketDc,
        // Sent by the webhook's "Test connection".
        ping: Some("diagnostics:ping"),
        parse: |event, body, _| events::bitbucket_dc(event, body),
    },
    id_header: "x-request-id",
    event_header: "x-event-key",
    proof_header: "x-hub-signature",
    verify: hub_signature,
    secrets: |_| vec![(BITBUCKET_DC_SECRET_ENV, None)],
};

/// Azure DevOps' events; its way in is its own (`azure_devops`).
pub(super) const AZURE_DEVOPS: Events = Events {
    source: WebhookSource::AzureDevops,
    // Sent by the subscription's "Test".
    ping: Some("service.hook.test"),
    parse: |event, body, _| events::azure_devops(event, body),
};

/// The secret Azure DevOps verifies with.
pub(super) const AZURE_DEVOPS_SECRETS: [(&str, ()); 1] = [(AZURE_DEVOPS_SECRET_ENV, ())];

/// A delivery that passed `forge`'s checks: its body, ID, event and the
/// path it came by.
pub(super) struct Admitted<'h> {
    pub body: Bytes,
    pub id: &'h str,
    pub event: &'h str,
    pub via: Option<Via>,
}

/// The body read and the sender verified as `forge` says; the refusal to
/// answer with otherwise.
pub(super) async fn admitted<'h>(
    hooks: &Hooks,
    forge: &Forge,
    headers: &'h HeaderMap,
    body: Body,
) -> Result<Admitted<'h>, Refusal> {
    let body = read(hooks, headers, body, forge.id_header).await?;
    let proof = super::header(headers, forge.proof_header);
    let secrets = (forge.secrets)(hooks);
    let (id, event, via) = admit(
        hooks,
        forge.events.source,
        &secrets,
        |s| (forge.verify)(s.expose().as_bytes(), &body, proof),
        headers,
        forge.id_header,
        forge.event_header,
    )
    .await?;
    Ok(Admitted {
        body,
        id,
        event,
        via,
    })
}

/// The answer to a verified delivery of `event`: `pong` to the forge's
/// ping, what its parser asks for to any other event.
pub(super) async fn answer_event(
    hooks: &Hooks,
    events: &Events,
    via: Option<Via>,
    id: &str,
    event: &str,
    body: &[u8],
) -> Handled {
    if events.ping == Some(event) {
        return Handled::new(
            answer(StatusCode::OK, json!({ "status": "pong" })),
            aegis_store::WebhookOutcome::Ping,
            None,
            None,
        );
    }
    let wanted = (events.parse)(event, body, hooks);
    deliver(
        hooks,
        DeliveryMeta {
            source: events.source,
            via,
            delivery: id,
            event,
        },
        wanted,
    )
    .await
}

/// A delivery to `forge`'s webhook, answered and recorded.
pub(super) async fn handle(
    hooks: &Hooks,
    forge: &Forge,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    let delivery = match admitted(hooks, forge, headers, body).await {
        Ok(delivery) => delivery,
        Err(refusal) => return refusal.into_response(),
    };
    let Admitted {
        body,
        id,
        event,
        via,
    } = delivery;
    answer_event(hooks, &forge.events, via, id, event, &body)
        .await
        .log(hooks, forge.events.source, id, event, &body)
        .await
}

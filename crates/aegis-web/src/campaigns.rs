//! Upgrade campaigns' page (#757): where each one is, the library's job and
//! every consumer's job and PR, what it spent against its ceiling, and the
//! button a maintainer presses once the library is merged and published.

use crate::auth::TenantStore;
use aegis_store::{CampaignId, StoreError};
use askama::Template;
use axum::Extension;
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect};
use serde::Deserialize;

use super::view::dollars;
use super::{Me, Nonce, WebError, WebResult, render};
use crate::auth::Access;
use crate::campaign::{self, CampaignError, CampaignView};

/// The most campaigns the page shows.
const PAGE_LIMIT: i64 = 50;

/// One campaign as the page shows it.
struct Row {
    view: CampaignView,
    spent: String,
    budget: String,
    /// The spend is at or over the ceiling.
    over: bool,
    can_publish: bool,
}

#[derive(Template)]
#[template(path = "campaigns.html")]
struct CampaignsPage<'a> {
    nonce: &'a str,
    me: &'a Me,
    rows: Vec<Row>,
    published: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct CampaignsQuery {
    #[serde(default)]
    done: String,
}

pub async fn page(
    TenantStore(store): TenantStore,
    Extension(nonce): Extension<Nonce>,
    Extension(access): Extension<Access>,
    Extension(me): Extension<Me>,
    Query(q): Query<CampaignsQuery>,
) -> WebResult {
    let mut rows = Vec::new();
    for c in store.campaigns(PAGE_LIMIT).await? {
        if !campaign::can_view(&access, &c) {
            continue;
        }
        let can_publish = c.state != aegis_store::CampaignState::FannedOut
            && c.repos()
                .iter()
                .all(|r| access.can(*r, aegis_store::RepoRole::Maintainer));
        let view = campaign::view(&store, c).await?;
        rows.push(Row {
            spent: dollars(view.spent_usd),
            budget: dollars(view.budget_usd),
            over: view.spent_usd >= view.budget_usd,
            can_publish,
            view,
        });
    }
    render(&CampaignsPage {
        nonce: nonce.as_str(),
        me: &me,
        rows,
        // A fixed word, never the request's own text.
        published: q.done == "published",
    })
}

pub async fn publish(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> WebResult {
    match campaign::publish_campaign(&store, &access, CampaignId(id)).await {
        Ok(_) => Ok(Redirect::to("/campaigns?done=published").into_response()),
        Err(CampaignError::Refused(why)) => Err(WebError::new(StatusCode::BAD_REQUEST, why)),
        Err(CampaignError::Forbidden(repo)) => Err(WebError::new(
            StatusCode::FORBIDDEN,
            format!("you need role maintainer in repo {}", repo.0),
        )),
        Err(CampaignError::Store(StoreError::NotFound(_))) => {
            Err(WebError::not_found(format!("campaign {id}")))
        }
        Err(CampaignError::Store(e)) => Err(e.into()),
    }
}

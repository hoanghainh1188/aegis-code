//! The API of upgrade campaigns (#757): make one, read where it is, and say
//! its library is merged and published.

use std::sync::Arc;

use aegis_lifecycle::Modes;
use aegis_store::{CampaignId, RepoRole, Store};
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};

use crate::api::{ApiError, ApiResult, ok};
use crate::auth::Access;
use crate::campaign::{self, CampaignError, CampaignRequest};

/// What the API reads the repos' recipes with.
pub(crate) type CampaignModes = Option<Arc<Modes>>;

/// The most campaigns one list shows.
const LIST_LIMIT: i64 = 100;

impl From<CampaignError> for ApiError {
    fn from(e: CampaignError) -> Self {
        match e {
            CampaignError::Refused(why) => ApiError::invalid(why),
            CampaignError::Forbidden(repo) => ApiError::forbidden(repo, RepoRole::Maintainer),
            CampaignError::Store(e) => ApiError::from(e),
        }
    }
}

pub(crate) async fn create(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    Extension(modes): Extension<CampaignModes>,
    body: Result<Json<CampaignRequest>, JsonRejection>,
) -> ApiResult {
    let Json(body) = body?;
    let made = campaign::create_campaign(&store, modes.as_deref(), &access, &body).await?;
    Ok(ok(StatusCode::CREATED, campaign::view(&store, made).await?))
}

pub(crate) async fn list(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
) -> ApiResult {
    let mut views = Vec::new();
    for c in store.campaigns(LIST_LIMIT).await? {
        if campaign::can_view(&access, &c) {
            views.push(campaign::view(&store, c).await?);
        }
    }
    Ok(ok(StatusCode::OK, views))
}

pub(crate) async fn show(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let found = store.campaign(CampaignId(id)).await?;
    let Some(c) = found.filter(|c| campaign::can_view(&access, c)) else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("campaign {id} not found"),
        ));
    };
    Ok(ok(StatusCode::OK, campaign::view(&store, c).await?))
}

pub(crate) async fn publish(
    State(store): State<Store>,
    Extension(access): Extension<Access>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult {
    let Path(id) = id?;
    let done = campaign::publish_campaign(&store, &access, CampaignId(id)).await?;
    Ok(ok(StatusCode::OK, campaign::view(&store, done).await?))
}

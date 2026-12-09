use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::Json;
use cs_core::api::Page;
use cs_core::model::{WebhookDeliveryDetail, WebhookDeliveryOutcome, WebhookDeliverySummary};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;
use crate::webhooks::{self, DeliveryFilter};

use super::{resolve_pagination, PaginationQuery};

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct DeliveriesQuery {
    /// `succeeded` | `failed` | `exhausted` | `skipped`.
    pub outcome: Option<String>,
    pub webhook_id: Option<Uuid>,
    #[serde(alias = "run_id")]
    pub run_id: Option<String>,
    /// Only deliveries triggered by runs of this job.
    pub job_id: Option<Uuid>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[utoipa::path(
    get,
    path = "/api/v1/webhook-deliveries",
    tag = "Settings",
    params(DeliveriesQuery),
    responses((status = 200, description = "Paginated callback delivery history", body = Page<WebhookDeliverySummary>))
)]
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<DeliveriesQuery>,
) -> Result<Json<Page<WebhookDeliverySummary>>, ApiError> {
    let outcome = match query.outcome.as_deref().filter(|value| !value.is_empty()) {
        Some(raw) => Some(
            WebhookDeliveryOutcome::from_str(raw)
                .map_err(|_| ApiError::bad_request(format!("invalid outcome `{raw}`")))?,
        ),
        None => None,
    };
    let (limit, offset) = resolve_pagination(&PaginationQuery {
        limit: query.limit,
        offset: query.offset,
    });
    let page = webhooks::list_deliveries(
        &state.store,
        &DeliveryFilter {
            outcome,
            webhook_id: query.webhook_id,
            run_id: query.run_id.filter(|value| !value.is_empty()),
            job_id: query.job_id,
            limit,
            offset,
        },
    )
    .await?;
    Ok(Json(page))
}

#[utoipa::path(
    get,
    path = "/api/v1/webhook-deliveries/{id}",
    tag = "Settings",
    params(("id" = i64, Path, description = "Delivery row id")),
    responses(
        (status = 200, description = "Recorded request and receiver response", body = WebhookDeliveryDetail),
        (status = 404, description = "Delivery not found")
    )
)]
pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<WebhookDeliveryDetail>, ApiError> {
    let id: i64 = id
        .parse()
        .map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))?;
    Ok(Json(webhooks::get_delivery(&state.store, id).await?))
}

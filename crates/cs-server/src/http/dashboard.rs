use axum::extract::{Query, State};
use axum::Json;
use chrono::{Duration, Utc};
use cs_core::api::DashboardSummary;
use serde::Deserialize;
use utoipa::IntoParams;

use crate::error::ApiError;
use crate::state::AppState;

#[derive(Debug, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct DashboardQuery {
    range_hours: Option<i64>,
}

#[utoipa::path(
    get,
    path = "/api/v1/dashboard/summary",
    tag = "Console",
    params(DashboardQuery),
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Dashboard counters", body = DashboardSummary))
)]
pub async fn summary(
    State(state): State<AppState>,
    Query(query): Query<DashboardQuery>,
) -> Result<Json<DashboardSummary>, ApiError> {
    let range_hours = query.range_hours.unwrap_or(24);
    if range_hours < 0 {
        return Err(ApiError::bad_request("rangeHours must be zero or greater"));
    }
    let queued_after = if range_hours == 0 {
        None
    } else {
        Some(
            Utc::now()
                .checked_sub_signed(Duration::hours(range_hours))
                .ok_or_else(|| ApiError::bad_request("rangeHours is too large"))?,
        )
    };
    let mut summary = state.store.dashboard_summary(queued_after).await?;
    let agents = state.primary_store.list_agents().await?;
    summary.agents_total = agents.len() as i64;
    summary.agents_online = agents
        .iter()
        .filter(|entry| entry.agent.status == cs_core::model::AgentStatus::Online)
        .count() as i64;
    Ok(Json(summary))
}

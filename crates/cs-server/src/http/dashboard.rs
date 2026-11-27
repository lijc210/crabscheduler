use axum::extract::State;
use axum::Json;
use cs_core::api::DashboardSummary;

use crate::error::ApiError;
use crate::state::AppState;

#[utoipa::path(
    get,
    path = "/api/v1/dashboard/summary",
    tag = "Console",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Dashboard counters", body = DashboardSummary))
)]
pub async fn summary(State(state): State<AppState>) -> Result<Json<DashboardSummary>, ApiError> {
    Ok(Json(state.store.dashboard_summary().await?))
}

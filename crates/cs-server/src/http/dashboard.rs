use axum::extract::State;
use axum::Json;
use cs_core::api::DashboardSummary;

use crate::error::ApiError;
use crate::state::AppState;

pub async fn summary(State(state): State<AppState>) -> Result<Json<DashboardSummary>, ApiError> {
    Ok(Json(state.store.dashboard_summary().await?))
}

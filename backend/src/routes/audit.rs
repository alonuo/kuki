use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{audit, auth, error::ApiError, models::AuditDto, AppState};

#[derive(Deserialize)]
pub struct AuditQuery {
    page: Option<i64>,
    limit: Option<i64>,
}

pub async fn list_audit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("audit:read")?;

    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * limit;

    let (total,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_logs")
        .fetch_one(&state.pool)
        .await?;
    let items: Vec<AuditDto> = sqlx::query_as(
        "SELECT id, actor_id, actor_name, action, target_type, target_id, detail, ip, created_at \
         FROM audit_logs ORDER BY id DESC LIMIT $1 OFFSET $2",
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "limit": limit
    })))
}

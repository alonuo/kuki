use axum::{extract::State, http::HeaderMap, Json};

use crate::{audit, auth, error::ApiError, settings, AppState};

pub async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<settings::SettingsDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("settings:manage")?;
    let stored = settings::load(&state.pool).await?;
    Ok(Json(settings::to_dto(&state.cfg(), &stored)))
}

pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<settings::SettingsInput>,
) -> Result<Json<settings::SettingsDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("settings:manage")?;
    let base = state.cfg();
    let mut stored = settings::load(&state.pool).await?;
    settings::patch(&mut stored, &input, &base)?;
    settings::save(&state.pool, &stored, Some(actor.id)).await?;
    let mut next = base;
    settings::apply(&mut next, &stored);
    let dto = settings::to_dto(&next, &stored);
    state.replace_config(next);
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "settings.update",
        "settings",
        "1",
        &format!("更新管理员面板设置：{}", settings::masked_summary(&dto)),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(dto))
}

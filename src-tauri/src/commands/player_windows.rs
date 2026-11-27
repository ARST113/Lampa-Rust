use crate::error::AppError;
use crate::state::AppState;
use serde_json::Value;
use tauri::{AppHandle, State, WebviewWindow};

#[cfg(windows)]
#[tauri::command(rename = "native_player_play")]
pub async fn native_player_play_trusted(
    request: Value,
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Value, AppError> {
    state.require_trusted(&window)?;
    crate::player::windows::native_player_play(app, request)
        .await
        .map_err(AppError::new)
}

#[cfg(windows)]
#[tauri::command(rename = "native_player_command")]
pub async fn native_player_command_trusted(
    request: Value,
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Value, AppError> {
    state.require_trusted(&window)?;
    crate::player::windows::native_player_command(app, request)
        .await
        .map_err(AppError::new)
}

#[cfg(windows)]
#[tauri::command(rename = "native_player_status")]
pub async fn native_player_status_trusted(
    request: Option<Value>,
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Value, AppError> {
    state.require_trusted(&window)?;
    crate::player::windows::native_player_status(app, request.unwrap_or(Value::Null))
        .await
        .map_err(AppError::new)
}

#[cfg(windows)]
#[tauri::command(rename = "native_player_capabilities")]
pub async fn native_player_capabilities_trusted(
    request: Option<Value>,
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Value, AppError> {
    state.require_trusted(&window)?;
    crate::player::windows::native_player_capabilities(app, request.unwrap_or(Value::Null))
        .await
        .map_err(AppError::new)
}

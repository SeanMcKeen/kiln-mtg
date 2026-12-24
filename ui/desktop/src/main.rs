//! Native desktop host. Engine/service lifetime is independent of this window.
mod bridge;
mod follow;
mod guest;
#[cfg(unix)]
mod stdio;
use bridge::{Connected, Desktop, error};
use kiln_protocol::workspace::*;
use std::path::PathBuf;
use tauri::Manager;
#[tauri::command]
fn guest_status(state: tauri::State<'_, guest::Guest>) -> Result<GuestStatus, WorkspaceError> {
    state.status()
}
#[tauri::command]
async fn guest_profiles(
    state: tauri::State<'_, guest::Guest>,
) -> Result<Vec<GuestProfile>, WorkspaceError> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.profiles())
        .await
        .map_err(|_| error(ErrorCode::Internal, "native profile worker stopped"))?
}
#[tauri::command]
fn guest_start(
    action: GuestStart,
    state: tauri::State<'_, guest::Guest>,
) -> Result<GuestStatus, WorkspaceError> {
    state.start(action)
}
#[tauri::command]
fn guest_leave(
    generation: U64,
    state: tauri::State<'_, guest::Guest>,
) -> Result<GuestStatus, WorkspaceError> {
    state.leave(generation)
}
#[tauri::command]
async fn guest_command(
    generation: U64,
    command: GuestCommand,
    state: tauri::State<'_, guest::Guest>,
) -> Result<FriendWireResult, WorkspaceError> {
    state.command(generation, command).await
}
#[tauri::command]
fn desktop_defaults() -> serde_json::Value {
    serde_json::json!({"workspace":std::env::var("KILN_WORKSPACE").unwrap_or_default(),"card_db":std::env::var("KILN_CARD_DB").unwrap_or_default()})
}
#[tauri::command]
async fn open_workspace(
    path: String,
    db_path: Option<String>,
    state: tauri::State<'_, Desktop>,
    guest: tauri::State<'_, guest::Guest>,
) -> Result<Connected, WorkspaceError> {
    if let Ok(status) = guest.status() {
        let _ = guest.leave(status.generation);
    }
    let generation = state.next_generation();
    let bridge = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || bridge.open(generation, path, db_path))
        .await
        .map_err(|e| error(ErrorCode::Internal, e.to_string()))?
}
#[tauri::command]
async fn workspace_command(
    generation: U64,
    request: Request,
    state: tauri::State<'_, Desktop>,
) -> Result<ResultPayload, WorkspaceError> {
    let bridge = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || bridge.request(generation, request))
        .await
        .map_err(|e| error(ErrorCode::Internal, e.to_string()))?
}

#[tauri::command]
async fn live_start(
    generation: U64,
    run_id: Id,
    configuration: String,
    game_index: U64,
    state: tauri::State<'_, Desktop>,
) -> Result<follow::Started, WorkspaceError> {
    let bridge = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        bridge.follow_start(generation, run_id, configuration, game_index)
    })
    .await
    .map_err(|e| error(ErrorCode::Internal, e.to_string()))?
}
#[tauri::command]
fn live_poll(
    generation: U64,
    stream_id: U64,
    state: tauri::State<'_, Desktop>,
) -> Result<follow::Batch, WorkspaceError> {
    state.follow_poll(generation, stream_id)
}
#[tauri::command]
fn live_stop(
    generation: U64,
    stream_id: U64,
    state: tauri::State<'_, Desktop>,
) -> Result<(), WorkspaceError> {
    state.follow_stop(generation, stream_id)
}
fn main() {
    if std::env::args().any(|arg| arg == "--build-info") {
        println!(
            "{}",
            serde_json::json!({"qa_fixtures_enabled":cfg!(feature="qa-fixtures"),"native_guest":true})
        );
        return;
    }
    let engine = std::env::var_os("KILN_ENGINE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .expect("desktop executable")
                .with_file_name(if cfg!(windows) { "kiln.exe" } else { "kiln" })
        });
    let state = Desktop::new(engine);
    #[cfg(unix)]
    if std::env::args().any(|arg| arg == "--stdio-bridge") {
        stdio::serve(&state, &guest::verification()).expect("desktop bridge verification");
        return;
    }
    tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            let root = app.path().app_data_dir()?.join("friends");
            app.manage(guest::production(root));
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(
                event,
                tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed
            ) {
                if let Some(guest) = window.app_handle().try_state::<guest::Guest>() {
                    if let Ok(status) = guest.status() {
                        let _ = guest.leave(status.generation);
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            open_workspace,
            workspace_command,
            desktop_defaults,
            live_start,
            live_poll,
            live_stop,
            guest_status,
            guest_profiles,
            guest_start,
            guest_leave,
            guest_command
        ])
        .run(tauri::generate_context!())
        .expect("Kiln desktop");
}

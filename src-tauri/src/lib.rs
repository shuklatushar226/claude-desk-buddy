mod events;
mod mood;
mod server;
mod state;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::{Emitter, Manager};

use events::StoredEvent;
use state::AppState;

#[cfg(target_os = "macos")]
use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior};

/// Make the window appear on every Space / virtual desktop and over fullscreen
/// apps by setting the native NSWindow collection behavior. The high-level
/// `alwaysOnTop` / `visibleOnAllWorkspaces` flags do not reliably do this on
/// current macOS, so we set it directly.
#[cfg(target_os = "macos")]
fn make_visible_everywhere(app: &tauri::App) {
    if let Some(window) = app.get_webview_window("main") {
        if let Ok(ptr) = window.ns_window() {
            // SAFETY: ns_window() returns a valid NSWindow pointer while the
            // window is alive, which it is throughout setup.
            let ns_window: &NSWindow = unsafe { &*ptr.cast::<NSWindow>() };
            ns_window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::Stationary
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[tauri::command]
fn recent_events(state: tauri::State<'_, Arc<AppState>>, n: usize) -> Vec<StoredEvent> {
    state.recent(n)
}

fn position_path(app: &tauri::AppHandle) -> PathBuf {
    let dir = app.path().app_config_dir().unwrap();
    std::fs::create_dir_all(&dir).ok();
    dir.join("position.json")
}

#[tauri::command]
fn save_position(app: tauri::AppHandle, x: i32, y: i32) {
    let _ = std::fs::write(position_path(&app), format!("[{x},{y}]"));
}

#[tauri::command]
fn load_position(app: tauri::AppHandle) -> Option<(i32, i32)> {
    let raw = std::fs::read_to_string(position_path(&app)).ok()?;
    serde_json::from_str::<(i32, i32)>(&raw).ok()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let shared = Arc::new(AppState::new(now_ms()));
            app.manage(shared.clone());

            #[cfg(target_os = "macos")]
            make_visible_everywhere(app);

            let handle = app.handle().clone();
            let server_state = shared.clone();
            tauri::async_runtime::spawn(server::run(handle, server_state));

            let tick_handle = app.handle().clone();
            let tick_state = shared.clone();
            tauri::async_runtime::spawn(async move {
                let mut last = None;
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    let mood = tick_state.tick(now_ms());
                    if last != Some(mood) {
                        let _ = tick_handle.emit("buddy://mood", mood);
                        last = Some(mood);
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            recent_events,
            save_position,
            load_position
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

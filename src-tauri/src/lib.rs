mod events;
mod mood;
mod server;
mod state;

use std::sync::Arc;

use tauri::{Emitter, Manager};

use events::StoredEvent;
use state::AppState;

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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let shared = Arc::new(AppState::new(now_ms()));
            app.manage(shared.clone());

            let _ = app.emit("buddy://mood", shared.mood.lock().unwrap().mood());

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
        .invoke_handler(tauri::generate_handler![recent_events])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

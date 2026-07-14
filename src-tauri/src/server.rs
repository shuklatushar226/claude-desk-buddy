use std::sync::Arc;

use axum::{extract::State, routing::post, Json, Router};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

use crate::events::Event;
use crate::state::AppState;

#[derive(Clone)]
struct Ctx {
    handle: AppHandle,
    state: Arc<AppState>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

async fn post_event(State(ctx): State<Ctx>, Json(event): Json<Event>) -> &'static str {
    let now = now_ms();
    let (stored, mood, notify) = ctx.state.ingest(event, now);
    let _ = ctx.handle.emit("buddy://event", &stored);
    let _ = ctx.handle.emit("buddy://mood", mood);
    // The native notification is the only channel that pierces fullscreen —
    // the governor rations it (dedupe / cooldown / mute / snooze).
    if let Some(n) = notify {
        if ctx.state.governor_should_notify(&n.dedupe_key, now) {
            let _ = ctx.handle.notification().builder().title(n.title).body(n.body).show();
        }
    }
    "ok"
}

pub async fn run(handle: AppHandle, state: Arc<AppState>) {
    let port: u16 = std::env::var("BUDDY_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(4991);
    let ctx = Ctx { handle, state };
    let app = Router::new().route("/event", post(post_event)).with_state(ctx);
    let addr = format!("127.0.0.1:{port}");
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            eprintln!("claude-desk-buddy listening on http://{addr}");
            let _ = axum::serve(listener, app).await;
        }
        Err(e) => eprintln!("claude-desk-buddy: failed to bind {addr}: {e}"),
    }
}

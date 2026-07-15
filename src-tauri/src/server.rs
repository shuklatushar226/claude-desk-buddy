use std::sync::Arc;

use axum::{extract::State, routing::post, Json, Router};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

use crate::events::{Event, StatusUpdate};
use crate::fleet::Severity;
use crate::state::AppState;

/// A latched status with no explicit ttl stays on the board this long by default.
const DEFAULT_STATUS_TTL_MS: u64 = 120_000;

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
    // Count the session toward the level game, and decide a spoken reaction, before
    // `ingest` consumes the event.
    let level_up = ctx.state.record_prompt(&event);
    let reaction = ctx.state.react_to_event(&event, now);
    let (stored, mood, notify) = ctx.state.ingest(event, now);
    let _ = ctx.handle.emit("buddy://event", &stored);
    let _ = ctx.handle.emit("buddy://mood", mood);
    if let Some(level) = level_up {
        let _ = ctx.handle.emit("buddy://levelup", level);
    }
    if let Some(r) = reaction {
        let _ = ctx.handle.emit("buddy://say", &r);
    }
    // The native notification is the only channel that pierces fullscreen —
    // the governor rations it (dedupe / cooldown / mute / snooze).
    if let Some(n) = notify {
        if ctx.state.governor_should_notify(&n.dedupe_key, now) {
            let _ = ctx.handle.notification().builder().title(n.title).body(n.body).show();
        }
    }
    "ok"
}

/// The latched-status verb: upsert a universal "thing" (git/CI/system/…) by
/// `source:key`. Mirrors `post_event`'s emit + governor-gated notify, but the
/// state lives on the board until its ttl lapses instead of streaming past.
async fn post_status(State(ctx): State<Ctx>, Json(update): Json<StatusUpdate>) -> &'static str {
    let now = now_ms();
    let sev = Severity::from_hint(&update.severity);
    let ttl = if update.ttl_ms == 0 { DEFAULT_STATUS_TTL_MS } else { update.ttl_ms };
    let (mood, notify) =
        ctx.state.ingest_status(&update.source, &update.key, sev, &update.line, ttl, now);
    // Ping any open card to refresh, and update the spark.
    let _ = ctx.handle.emit("buddy://event", &update);
    let _ = ctx.handle.emit("buddy://mood", mood);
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
    let app = Router::new()
        .route("/event", post(post_event))
        .route("/status", post(post_status))
        .with_state(ctx);
    let addr = format!("127.0.0.1:{port}");
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            eprintln!("claude-desk-buddy listening on http://{addr}");
            let _ = axum::serve(listener, app).await;
        }
        Err(e) => eprintln!("claude-desk-buddy: failed to bind {addr}: {e}"),
    }
}

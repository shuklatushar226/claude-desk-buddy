mod battery;
mod config;
mod events;
mod fleet;
mod game;
mod mood;
mod redact;
mod server;
mod spotify;
mod state;
mod watchers;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::{Emitter, Manager};

use config::Config;
use events::StoredEvent;
use fleet::{SessionCard, TermInfo};
use state::AppState;

#[cfg(target_os = "macos")]
use objc2_app_kit::{NSPanel, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask};

/// Make the window appear on every Space / virtual desktop and over fullscreen
/// apps by setting the native NSWindow collection behavior. The high-level
/// `alwaysOnTop` / `visibleOnAllWorkspaces` flags do not reliably do this on
/// current macOS, so we set it directly.
#[cfg(target_os = "macos")]
fn make_visible_everywhere(window: &tauri::WebviewWindow) {
    let ptr = match window.ns_window() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[buddy] make_visible_everywhere: ns_window() failed: {e}");
            return;
        }
    };
    // Reclass the plain NSWindow into an NSPanel. NSPanel subclasses NSWindow,
    // so every NSWindow method we use keeps working — but the window server now
    // admits it into other apps' fullscreen Spaces, exactly as it does for the
    // Spotlight / Raycast field (which are non-activating panels). A plain
    // NSWindow is refused entry to another app's fullscreen no matter the flags.
    // SAFETY: valid live NSWindow pointer; reclassed once, on the main thread.
    let obj: &objc2::runtime::AnyObject = unsafe { &*ptr.cast::<objc2::runtime::AnyObject>() };
    let Some(panel_cls) = objc2::runtime::AnyClass::get(c"NSPanel") else {
        eprintln!("[buddy] NSPanel class not found");
        return;
    };
    unsafe { objc2::runtime::AnyObject::set_class(obj, panel_cls) };

    let panel: &NSPanel = unsafe { &*ptr.cast::<NSPanel>() };
    // Non-activating floating panel: floats above without stealing focus; the
    // activity card can still take clicks (becomesKeyOnlyIfNeeded).
    panel.setStyleMask(panel.styleMask() | NSWindowStyleMask::NonactivatingPanel);
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);

    // Every Space (incl. other apps' fullscreen), above everything, at the front.
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    panel.setLevel(objc2_app_kit::NSScreenSaverWindowLevel);

    eprintln!(
        "[buddy] visibility set: class={:?} collectionBehavior=0x{:x} level={}",
        obj.class().name(),
        panel.collectionBehavior().0,
        panel.level()
    );
}

/// Order the window to the front without activating (non-activating panel).
/// Called after positioning so the window's first appearance is already on the
/// current Space / monitor / fullscreen, not a flash on the home display.
#[cfg(target_os = "macos")]
fn order_front(window: &tauri::WebviewWindow) {
    if let Ok(ptr) = window.ns_window() {
        // SAFETY: valid live NSWindow pointer on the main thread.
        let ns: &NSWindow = unsafe { &*ptr.cast::<NSWindow>() };
        ns.orderFrontRegardless();
    }
}

/// The largest in-monitor offset that still leaves the window fully on-screen.
/// Monitor sizes and window positions are PHYSICAL pixels, so the window's own
/// physical `outer_size` must be used here — the 160×160 in tauri.conf.json is
/// LOGICAL, i.e. 320×320 on a 2× Retina display. Subtracting the logical size
/// from physical bounds is what let the pet hang off the bottom of the screen.
fn window_bounds(window: &tauri::WebviewWindow, monitor: &tauri::Monitor) -> (i32, i32) {
    let size = window
        .outer_size()
        .unwrap_or_else(|_| tauri::PhysicalSize::new(320, 320));
    let max_x = (monitor.size().width as i32 - size.width as i32).max(0);
    let max_y = (monitor.size().height as i32 - size.height as i32).max(0);
    (max_x, max_y)
}

/// Ease-in-out cubic for `t` in [0,1] — accelerate out, decelerate in. Used for the
/// cross-screen transition glide. Pure.
fn ease_in_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Move `cur` toward `target` by at most `max_step` (used to ramp speed smoothly —
/// acceleration/deceleration instead of instant velocity changes). Pure.
fn approach(cur: f64, target: f64, max_step: f64) -> f64 {
    let d = target - cur;
    if d.abs() <= max_step {
        target
    } else {
        cur + d.signum() * max_step
    }
}

/// Rotate `heading` toward `desired` by at most `max_delta` radians, taking the
/// shortest arc across the ±π wrap (so turns curve the short way, never spin).
/// Result normalized to (-π, π]. Pure, so the steering is unit-tested.
fn turn_toward(heading: f64, desired: f64, max_delta: f64) -> f64 {
    use std::f64::consts::PI;
    // Shortest signed angular difference in (-π, π].
    let mut diff = (desired - heading) % (2.0 * PI);
    if diff > PI {
        diff -= 2.0 * PI;
    } else if diff <= -PI {
        diff += 2.0 * PI;
    }
    let step = diff.clamp(-max_delta, max_delta);
    let mut h = heading + step;
    // Normalize to (-π, π].
    h = (h + PI).rem_euclid(2.0 * PI) - PI;
    h
}

/// Place the window on the monitor the cursor is currently on, at the saved
/// offset-within-monitor (default near the top-left). This makes the buddy
/// launch on the screen the user is actually using, not the primary display.
fn place_on_current_screen(window: &tauri::WebviewWindow) {
    const DEFAULT_OFFSET: (i32, i32) = (40, 40);
    let saved = read_saved_offset(window.app_handle()).unwrap_or(DEFAULT_OFFSET);
    let Ok(cursor) = window.cursor_position() else {
        return;
    };
    let target = match window.monitor_from_point(cursor.x, cursor.y) {
        Ok(Some(m)) => m,
        _ => match window.primary_monitor() {
            Ok(Some(m)) => m,
            _ => return,
        },
    };
    let (max_x, max_y) = window_bounds(window, &target);
    // An offset saved on a different (taller/wider) display doesn't fit here.
    // Clamping it would jam the pet flush against an edge — under the Dock, where
    // it reads as "gone" — so fall back to the default corner instead.
    let (off_x, off_y) = if saved.0 > max_x || saved.1 > max_y || saved.0 < 0 || saved.1 < 0 {
        DEFAULT_OFFSET
    } else {
        saved
    };
    let x = target.position().x + off_x.clamp(0, max_x);
    let y = target.position().y + off_y.clamp(0, max_y);
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

/// Periodically re-assert all-spaces behavior, high level, and front ordering on
/// the MAIN thread (cheap, ~1/sec) so the buddy stays on top as other windows
/// come and go. Note: this keeps it visible across normal Spaces and over app
/// windows, but macOS will not admit a non-activating window into another app's
/// native-fullscreen Space via public APIs — that case is a known limitation.
#[cfg(target_os = "macos")]
fn spawn_keep_on_top(app: tauri::AppHandle, transitioning: Arc<AtomicBool>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let app2 = app.clone();
        let transitioning = transitioning.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(w) = app2.get_webview_window("main") {
                // Don't re-assert front on a hidden pet — that would un-hide it.
                if !w.is_visible().unwrap_or(false) {
                    return;
                }
                // Safety net: if the pet's rect intersects NO monitor (a bad saved
                // offset, a drag off-screen), pull it back so it can't get stuck
                // invisible. Uses explicit rect-intersection over available_monitors
                // (all physical px) rather than monitor_from_point, which gave flaky
                // false-negatives that fought the walker.
                if let (Ok(pos), Ok(mons)) = (w.outer_position(), w.available_monitors()) {
                    let sz = w.outer_size().unwrap_or(tauri::PhysicalSize::new(320, 320));
                    let (wx, wy, ww, wh) = (pos.x, pos.y, sz.width as i32, sz.height as i32);
                    let on_screen = mons.iter().any(|m| {
                        let (mp, ms) = (m.position(), m.size());
                        wx < mp.x + ms.width as i32
                            && wx + ww > mp.x
                            && wy < mp.y + ms.height as i32
                            && wy + wh > mp.y
                    });
                    // ...but not mid-transition: the window is legitimately flying
                    // through the dead-space between monitors then.
                    if !mons.is_empty() && !on_screen && !transitioning.load(Ordering::Relaxed) {
                        place_on_current_screen(&w);
                    }
                }
                if let Ok(ptr) = w.ns_window() {
                    // SAFETY: valid NSWindow pointer for the live window; called
                    // on the main thread as AppKit requires.
                    let ns: &NSWindow = unsafe { &*ptr.cast::<NSWindow>() };
                    ns.setCollectionBehavior(
                        NSWindowCollectionBehavior::CanJoinAllSpaces
                            | NSWindowCollectionBehavior::FullScreenAuxiliary
                            | NSWindowCollectionBehavior::Stationary,
                    );
                    ns.setLevel(objc2_app_kit::NSScreenSaverWindowLevel);
                    ns.orderFrontRegardless();
                }
            }
        });
    });
}

/// A single window can only live on one physical display. To make the buddy
/// "follow the active screen" across multiple monitors, poll the cursor's
/// monitor and hop the window onto it when the user moves to another display,
/// preserving the buddy's offset within the monitor. All coordinates are
/// Tauri physical pixels (top-left origin) — no native conversion needed.
fn spawn_screen_follow(window: tauri::WebviewWindow, transitioning: Arc<AtomicBool>) {
    use std::time::{Duration, Instant};
    const FRAME: Duration = Duration::from_micros(16_667); // ~60fps
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(300));
        // Skip while the pet is hidden — nothing to follow.
        if !window.is_visible().unwrap_or(false) {
            continue;
        }
        let Ok(cursor) = window.cursor_position() else {
            continue;
        };
        let Ok(Some(target)) = window.monitor_from_point(cursor.x, cursor.y) else {
            continue;
        };
        let Ok(Some(current)) = window.current_monitor() else {
            continue;
        };
        // Already on the monitor the cursor is on — nothing to do.
        if current.position() == target.position() {
            continue;
        }
        let Ok(win_pos) = window.outer_position() else {
            continue;
        };
        // Land at the same in-monitor offset, clamped fully on-screen on the
        // (possibly differently sized/scaled) target.
        let (max_x, max_y) = window_bounds(&window, &target);
        let off_x = (win_pos.x - current.position().x).clamp(0, max_x);
        let off_y = (win_pos.y - current.position().y).clamp(0, max_y);
        let (sx, sy) = (win_pos.x as f64, win_pos.y as f64);
        let (ex, ey) = ((target.position().x + off_x) as f64, (target.position().y + off_y) as f64);

        // Glide across the global coordinate plane instead of teleporting. Duration
        // scales gently with distance. Pause the walker + safety net for the flight.
        let dist = ((ex - sx).powi(2) + (ey - sy).powi(2)).sqrt();
        let dur = (dist / 3600.0).clamp(0.35, 0.65);
        // Tell the frontend which way to lean the "leap" flourish.
        let dir = if (ex - sx).abs() >= (ey - sy).abs() {
            if ex >= sx { "right" } else { "left" }
        } else if ey >= sy {
            "down"
        } else {
            "up"
        };
        transitioning.store(true, Ordering::Relaxed);
        let _ = window.emit("buddy://leap", serde_json::json!({ "dir": dir, "ms": (dur * 1000.0) as u64 }));
        let t0 = Instant::now();
        loop {
            let frame = Instant::now();
            let p = t0.elapsed().as_secs_f64() / dur;
            if p >= 1.0 {
                break;
            }
            let e = ease_in_out_cubic(p);
            let x = (sx + (ex - sx) * e).round() as i32;
            let y = (sy + (ey - sy) * e).round() as i32;
            let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
            pace(frame, FRAME);
        }
        let _ = window.set_position(tauri::PhysicalPosition::new(ex.round() as i32, ey.round() as i32));
        transitioning.store(false, Ordering::Relaxed);
    });
}

/// Autonomous walking: when the pet is "movable", it strolls smoothly around its
/// current screen — even ~60fps pacing, a steered (curving) heading, eased
/// acceleration/deceleration, a gentle speed-scaled footstep bob, and organic
/// pauses. Gated ONLY on the movable toggle; dragging and screen-follow stay live
/// in both states (an external move is detected and the walk resumes from there).
/// Pauses while the pet is hidden or the activity panel is open.
fn spawn_wander(window: tauri::WebviewWindow, state: Arc<AppState>, transitioning: Arc<AtomicBool>) {
    use std::f64::consts::PI;
    use std::time::{Duration, Instant};
    const FRAME: Duration = Duration::from_micros(16_667); // ~60fps
    const CRUISE: f64 = 90.0; // px/s stroll speed
    const ACCEL: f64 = 200.0; // px/s^2 (reaches cruise in ~0.45s)
    const MAX_TURN: f64 = 2.8; // rad/s (~160°/s) — gentle curves
    const BRAKE_DIST: f64 = 70.0; // start slowing this far from a rest waypoint
    // Arrival radius must exceed the cruise turning radius (v/ω ≈ 90/2.8 ≈ 32px),
    // else the pet can orbit a waypoint it can't turn tightly enough to reach.
    const ARRIVE_PX: f64 = 45.0;
    const LEG_TIMEOUT_S: f64 = 8.0; // re-plan if a leg drags on (anti-orbit safety)
    const BOB_AMP: f64 = 2.5;
    const BOB_HZ: f64 = 2.0;
    const RESYNC_PX: f64 = 8.0; // divergence that means "something else moved us"

    std::thread::spawn(move || {
        // Tiny xorshift64 seeded from the clock — no rng crate. Owned by the thread.
        let mut rng: u64 = now_ms().wrapping_mul(0x9E3779B97F4A7C15) | 1;
        let mut next = |bound: u32| -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            if bound == 0 { 0 } else { (rng % bound as u64) as u32 }
        };

        // Motion state, in ABSOLUTE physical pixels (un-bobbed).
        let mut pos: Option<(f64, f64)> = None;
        let mut target: Option<(f64, f64)> = None;
        let mut rest_at_target = false;
        let mut heading = 0.0f64; // radians
        let mut speed = 0.0f64; // px/s (eased)
        let mut rest_s = 0.0f64; // remaining rest, seconds
        let mut leg_s = 0.0f64; // time on the current leg (anti-orbit timeout)
        let mut phase = 0.0f64; // bob phase
        let mut last_set = (i32::MIN, i32::MIN);
        let mut prev = Instant::now();

        loop {
            let frame_start = Instant::now();
            // Real elapsed time, clamped so a late/paused frame never jumps the pet.
            let dt = (frame_start - prev).as_secs_f64().min(0.05);
            prev = frame_start;

            // Guards — clear state so we re-sync cleanly on resume.
            let paused_logical = match (window.inner_size(), window.scale_factor()) {
                (Ok(sz), Ok(sf)) if sf > 0.0 => sz.width as f64 / sf > 200.0,
                _ => false,
            };
            // Yield entirely during a cross-screen transition — screen-follow owns
            // the window then; we re-sync onto the new monitor when it finishes.
            if !state.is_pet_movable()
                || !window.is_visible().unwrap_or(false)
                || paused_logical
                || transitioning.load(Ordering::Relaxed)
            {
                pos = None;
                target = None;
                speed = 0.0;
                pace(frame_start, FRAME);
                continue;
            }
            let (Ok(Some(monitor)), Ok(wpos)) = (window.current_monitor(), window.outer_position())
            else {
                pace(frame_start, FRAME);
                continue;
            };
            let (max_x, max_y) = window_bounds(&window, &monitor);
            if max_x == 0 && max_y == 0 {
                pace(frame_start, FRAME);
                continue;
            }
            let (mx, my) = (monitor.position().x, monitor.position().y);
            let (lo_x, lo_y) = (mx as f64, my as f64);
            let (hi_x, hi_y) = ((mx + max_x) as f64, (my + max_y) as f64);

            // External-move detection (drag / screen-follow hop): adopt the actual
            // spot and re-plan so walking resumes naturally from there.
            let external = last_set == (i32::MIN, i32::MIN)
                || (wpos.x - last_set.0).abs() as f64 > RESYNC_PX
                || (wpos.y - last_set.1).abs() as f64 > RESYNC_PX;
            if pos.is_none() || external {
                pos = Some((wpos.x as f64, wpos.y as f64));
                target = None;
                speed = 0.0;
            }
            let (mut px, mut py) = pos.unwrap();
            px = px.clamp(lo_x, hi_x);
            py = py.clamp(lo_y, hi_y);

            // Resting — ease speed to zero and hold; skip the window move entirely.
            if rest_s > 0.0 {
                rest_s -= dt;
                speed = approach(speed, 0.0, ACCEL * dt);
                pos = Some((px, py));
                pace(frame_start, FRAME);
                continue;
            }

            // Pick a waypoint (moderate hop) when we don't have one.
            if target.is_none() {
                let r = |n: &mut dyn FnMut(u32) -> u32| n(1_000_000) as f64 / 1_000_000.0;
                let reach_x = (max_x as f64 * 0.45).max(60.0);
                let reach_y = (max_y as f64 * 0.45).max(60.0);
                let tx = (px + (r(&mut next) * 2.0 - 1.0) * reach_x).clamp(lo_x, hi_x);
                let ty = (py + (r(&mut next) * 2.0 - 1.0) * reach_y).clamp(lo_y, hi_y);
                target = Some((tx, ty));
                rest_at_target = next(100) < 40; // ~40% of legs end in a pause
                leg_s = 0.0;
            }
            leg_s += dt;
            let (tx, ty) = target.unwrap();
            let (dx, dy) = (tx - px, ty - py);
            let dist = (dx * dx + dy * dy).sqrt();

            // Reached it (or a leg dragged on — anti-orbit)? Rest, or flow onward.
            if dist <= ARRIVE_PX || leg_s > LEG_TIMEOUT_S {
                target = None;
                if rest_at_target {
                    rest_s = 1.2 + next(2_300) as f64 / 1000.0; // 1.2–3.5s
                }
                pos = Some((px, py));
                pace(frame_start, FRAME);
                continue;
            }

            // Steer the heading toward the waypoint (curved turns), and ease speed:
            // brake within BRAKE_DIST of a rest waypoint, else cruise.
            heading = turn_toward(heading, dy.atan2(dx), MAX_TURN * dt);
            let want = if rest_at_target && dist < BRAKE_DIST {
                (CRUISE * (dist / BRAKE_DIST)).max(12.0)
            } else {
                CRUISE
            };
            speed = approach(speed, want, ACCEL * dt);

            // Advance, clamp on-screen; a clamp against an edge → re-plan (turn away).
            let nx = (px + heading.cos() * speed * dt).clamp(lo_x, hi_x);
            let ny = (py + heading.sin() * speed * dt).clamp(lo_y, hi_y);
            if ((nx <= lo_x || nx >= hi_x) && dx.abs() > 1.0)
                || ((ny <= lo_y || ny >= hi_y) && dy.abs() > 1.0)
            {
                target = None;
            }
            pos = Some((nx, ny));

            // Footstep bob, amplitude scaled by current speed (flat at rest).
            phase += 2.0 * PI * BOB_HZ * dt;
            let bob = phase.sin() * BOB_AMP * (speed / CRUISE).min(1.0);
            let cx = nx.round() as i32;
            let cy = (ny + bob).clamp(lo_y, hi_y).round() as i32;
            let _ = window.set_position(tauri::PhysicalPosition::new(cx, cy));
            last_set = (cx, cy);

            pace(frame_start, FRAME);
        }
    });
}

/// Sleep the remainder of a fixed frame budget (even pacing; no pile-up if late).
fn pace(frame_start: std::time::Instant, frame: std::time::Duration) {
    let elapsed = frame_start.elapsed();
    if elapsed < frame {
        std::thread::sleep(frame - elapsed);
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

/// Click-to-beeline: acknowledge the longest-waiting beckon and raise the exact
/// terminal pane the agent is blocked in. Returns true if it beelined.
#[tauri::command]
fn beeline_worst(app: tauri::AppHandle, state: tauri::State<'_, Arc<AppState>>) -> bool {
    let Some(target) = state.worst_beckon() else {
        return false;
    };
    let now = now_ms();
    state.ack(&target.key, now);
    raise_terminal(&target.term, &target.cwd);
    // Reflect the acknowledgement on the spark immediately.
    let _ = app.emit("buddy://mood", state.tick(now));
    true
}

/// The whole fleet as worst-first card rows for the activity card.
#[tauri::command]
fn fleet_roster(state: tauri::State<'_, Arc<AppState>>) -> Vec<SessionCard> {
    state.roster(now_ms())
}

/// Current leveling snapshot (level + progress) for the character/level panel.
#[tauri::command]
fn get_progress(state: tauri::State<'_, Arc<AppState>>) -> game::Progress {
    state.progress()
}

/// The persisted settings (character/name/accent/mute/snooze/enabled sources).
#[tauri::command]
fn get_config(state: tauri::State<'_, Arc<AppState>>) -> Config {
    state.config_snapshot()
}

/// Replace the persisted settings wholesale (settings UI writes the full object).
#[tauri::command]
fn set_config(state: tauri::State<'_, Arc<AppState>>, config: Config) {
    state.set_config(config);
}

/// Per-row "Go →": acknowledge (if beckoning) and raise that session's terminal.
#[tauri::command]
fn beeline_session(app: tauri::AppHandle, state: tauri::State<'_, Arc<AppState>>, key: String) -> bool {
    let Some(target) = state.beeline_target(&key) else {
        return false;
    };
    let now = now_ms();
    state.ack(&target.key, now);
    raise_terminal(&target.term, &target.cwd);
    let _ = app.emit("buddy://mood", state.tick(now));
    true
}

/// Best-effort raise of the terminal an agent is blocked in — tmux by pane,
/// iTerm2 by session id, Terminal.app by tty — falling back to opening the cwd.
/// (macOS will prompt once for Automation permission to control the terminal.)
///
/// Terminal identities come from the shell env at hook time and are interpolated
/// into AppleScript, so they are strictly validated first (a poisoned
/// `ITERM_SESSION_ID`/tty must never become executable AppleScript). tmux args go
/// straight to the binary (no shell), so they carry no injection risk.
fn raise_terminal(term: &TermInfo, cwd: &str) {
    use std::process::Command;
    if is_tmux_pane(&term.tmux) {
        let _ = Command::new("tmux").args(["select-pane", "-t", &term.tmux]).status();
        let _ = Command::new("tmux").args(["switch-client", "-t", &term.tmux]).status();
        return; // a pane switch is a terminal action — don't also pop Finder.
    }
    if let Some(id) = iterm_session_id(&term.iterm) {
        let script = format!(
            "tell application \"iTerm2\"\n  activate\n  repeat with w in windows\n    repeat with t in tabs of w\n      repeat with s in sessions of t\n        if id of s is \"{id}\" then\n          select w\n          tell t to select\n          tell s to select\n          return\n        end if\n      end repeat\n    end repeat\n  end repeat\nend tell"
        );
        let _ = Command::new("osascript").args(["-e", &script]).status();
        return;
    }
    if is_safe_tty(&term.tty) {
        let script = format!(
            "tell application \"Terminal\"\n  activate\n  repeat with w in windows\n    repeat with t in tabs of w\n      if tty of t is \"{}\" then\n        set selected tab of w to t\n        set frontmost of w to true\n        return\n      end if\n    end repeat\n  end repeat\nend tell",
            term.tty
        );
        let _ = Command::new("osascript").args(["-e", &script]).status();
        return;
    }
    if !cwd.is_empty() {
        let _ = Command::new("open").arg(cwd).status();
    }
}

fn is_tmux_pane(s: &str) -> bool {
    !s.is_empty() && s.starts_with('%') && s[1..].chars().all(|c| c.is_ascii_digit())
}

/// $ITERM_SESSION_ID is "w0t0p0:UUID"; iTerm's session `id` is the trailing UUID.
/// Returns it only if it is a safe identifier (alphanumeric + '-').
fn iterm_session_id(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let id = raw.rsplit(':').next().unwrap_or(raw);
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Some(id.to_string())
    } else {
        None
    }
}

fn is_safe_tty(s: &str) -> bool {
    s.starts_with("/dev/tty") && s.len() > 8 && s["/dev/".len()..].chars().all(|c| c.is_ascii_alphanumeric())
}

fn position_path(app: &tauri::AppHandle) -> PathBuf {
    let dir = app.path().app_config_dir().unwrap();
    std::fs::create_dir_all(&dir).ok();
    dir.join("position.json")
}

/// Persist the window position as an OFFSET relative to its current monitor's
/// origin, so on the next launch we can re-apply it to whatever screen the user
/// is on (rather than pinning it to one display's absolute coordinates).
#[tauri::command]
fn save_position(app: tauri::AppHandle, x: i32, y: i32) {
    // Resolve the monitor by the window's OWN top-left corner (falling back to the
    // window centre, then current_monitor) — `current_monitor()` alone can report
    // the primary display while the window lives on another, subtracting the wrong
    // origin. Then CLAMP the offset to that monitor's on-screen bounds, so a stale
    // or miscomputed value can never persist an off-screen position (e.g. the
    // [2512,3774] that stranded the pet). A clamped offset is always re-applicable.
    let Some(w) = app.get_webview_window("main") else {
        return;
    };
    let Some(m) = w
        .monitor_from_point(x as f64, y as f64)
        .ok()
        .flatten()
        .or_else(|| w.current_monitor().ok().flatten())
    else {
        return;
    };
    let (max_x, max_y) = window_bounds(&w, &m);
    let off_x = (x - m.position().x).clamp(0, max_x);
    let off_y = (y - m.position().y).clamp(0, max_y);
    let _ = std::fs::write(position_path(&app), format!("[{},{}]", off_x, off_y));
}

/// Read the saved offset-within-monitor written by `save_position`.
fn read_saved_offset(app: &tauri::AppHandle) -> Option<(i32, i32)> {
    let raw = std::fs::read_to_string(position_path(app)).ok()?;
    serde_json::from_str::<(i32, i32)>(&raw).ok()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            // Run as an accessory (agent) app — no Dock icon, and, crucially,
            // its window is exempt from Stage Manager's per-app staging, so the
            // buddy stays visible when you switch apps/stages instead of being
            // swept away with the previous app's windows.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            // Load persisted settings (mute/snooze/character) from the same dir as
            // position.json, so tray toggles survive a relaunch.
            let config_dir = app.path().app_config_dir().unwrap_or_default();
            let shared = Arc::new(AppState::with_dir(config_dir));
            app.manage(shared.clone());

            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "macos")]
                make_visible_everywhere(&window);
                // Position on the screen the user is currently on, THEN show it —
                // so it appears where they are (current Space / monitor / over a
                // fullscreen app) instead of flashing onto the primary display.
                place_on_current_screen(&window);
                // Honor a persisted "hidden" state: keep the app (server/hooks/tray)
                // running but leave the pet off-screen until the user shows it.
                if !shared.is_pet_hidden() {
                    let _ = window.show();
                    #[cfg(target_os = "macos")]
                    order_front(&window);
                }
                // Autonomous wandering (movable pet), then follow the active screen
                // across monitors with an animated glide. A shared flag pauses the
                // walker + safety net while screen-follow owns the window mid-flight.
                let transitioning = Arc::new(AtomicBool::new(false));
                spawn_wander(window.clone(), shared.clone(), transitioning.clone());
                spawn_screen_follow(window, transitioning.clone());
                // Keep re-asserting front on the active space (incl. fullscreen).
                #[cfg(target_os = "macos")]
                spawn_keep_on_top(app.handle().clone(), transitioning.clone());
            }

            let handle = app.handle().clone();
            let server_state = shared.clone();
            tauri::async_runtime::spawn(server::run(handle, server_state));

            // Universal in-process watchers — a dev signal (git) and a life signal
            // (battery). Both are capped board-only/Alert in state::source_cap, so
            // they add to the card without turning the pet into a firehose.
            watchers::spawn_battery(app.handle().clone(), shared.clone());
            watchers::spawn_git(app.handle().clone(), shared.clone());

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

            // Menu-bar (status) icon with a Quit item. The app runs as an
            // accessory (no Dock icon), so this is the real way to quit it —
            // no more `pkill`.
            {
                use tauri::menu::{Menu, MenuItem};
                use tauri::tray::TrayIconBuilder;
                // Labels reflect current state (dynamic): the action to take, not the state.
                let hidden = shared.is_pet_hidden();
                let movable = shared.is_pet_movable();
                let character = MenuItem::with_id(app, "character", "Character & Level\u{2026}", true, None::<&str>)?;
                let toggle_pet = MenuItem::with_id(app, "toggle_pet", if hidden { "Show pet" } else { "Hide pet" }, true, None::<&str>)?;
                let wander = MenuItem::with_id(app, "wander", if movable { "Make immovable" } else { "Make movable" }, true, None::<&str>)?;
                let quiet = MenuItem::with_id(app, "quiet", "Quiet the pet (toggle bubbles)", true, None::<&str>)?;
                let mute = MenuItem::with_id(app, "mute", "Mute / unmute notifications", true, None::<&str>)?;
                let snooze = MenuItem::with_id(app, "snooze", "Snooze notifications 30 min", true, None::<&str>)?;
                let quit = MenuItem::with_id(app, "quit", "Quit claude-desk-buddy", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&character, &toggle_pet, &wander, &quiet, &mute, &snooze, &quit])?;
                // Cloned handles so the event closure can update labels in place.
                let toggle_pet_h = toggle_pet.clone();
                let wander_h = wander.clone();
                let _tray = TrayIconBuilder::with_id("buddy-tray")
                    .icon(app.default_window_icon().unwrap().clone())
                    .tooltip("claude-desk-buddy")
                    .menu(&menu)
                    .on_menu_event(move |app, event| match event.id().as_ref() {
                        "quit" => app.exit(0),
                        "character" => {
                            let _ = app.emit("buddy://open-panel", ());
                        }
                        // Hide the pet off-screen while keeping the app (server / hooks
                        // / tray) running; toggling shows it again on the current Space.
                        "toggle_pet" => {
                            if let Some(w) = app.get_webview_window("main") {
                                let hide = w.is_visible().unwrap_or(true);
                                if hide {
                                    let _ = w.hide();
                                } else {
                                    place_on_current_screen(&w);
                                    let _ = w.show();
                                    #[cfg(target_os = "macos")]
                                    order_front(&w);
                                }
                                app.state::<Arc<AppState>>().set_pet_hidden(hide);
                                let _ = toggle_pet_h.set_text(if hide { "Show pet" } else { "Hide pet" });
                            }
                        }
                        // Toggle autonomous wandering (dragging + screen-follow stay on).
                        "wander" => {
                            let movable = app.state::<Arc<AppState>>().toggle_pet_movable();
                            let _ = wander_h.set_text(if movable { "Make immovable" } else { "Make movable" });
                        }
                        "quiet" => {
                            let talks = app.state::<Arc<AppState>>().toggle_pet_talks();
                            eprintln!("[buddy] pet {}", if talks { "talking" } else { "quiet" });
                        }
                        "mute" => {
                            let muted = app.state::<Arc<AppState>>().toggle_mute();
                            eprintln!("[buddy] notifications {}", if muted { "muted" } else { "unmuted" });
                        }
                        "snooze" => {
                            app.state::<Arc<AppState>>().snooze(now_ms() + 30 * 60 * 1000);
                        }
                        _ => {}
                    })
                    .build(app)?;
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            recent_events,
            save_position,
            beeline_worst,
            fleet_roster,
            beeline_session,
            get_config,
            set_config,
            get_progress,
            battery::get_batteries,
            spotify::spotify_state,
            spotify::spotify_playpause,
            spotify::spotify_next,
            spotify::spotify_prev,
            spotify::spotify_activate
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::{approach, ease_in_out_cubic, turn_toward};
    use std::f64::consts::PI;

    #[test]
    fn ease_endpoints_and_midpoint() {
        assert!((ease_in_out_cubic(0.0) - 0.0).abs() < 1e-9);
        assert!((ease_in_out_cubic(1.0) - 1.0).abs() < 1e-9);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-9); // symmetric
        assert!(ease_in_out_cubic(0.25) < 0.25); // slow start
        assert_eq!(ease_in_out_cubic(1.5), 1.0); // clamped
    }

    #[test]
    fn approach_ramps_and_snaps() {
        assert!((approach(0.0, 100.0, 10.0) - 10.0).abs() < 1e-9); // ramp up
        assert!((approach(100.0, 0.0, 10.0) - 90.0).abs() < 1e-9); // ramp down
        assert!((approach(5.0, 7.0, 10.0) - 7.0).abs() < 1e-9); // within step → snap
    }

    #[test]
    fn turn_toward_takes_shortest_arc() {
        // Turn toward +90°, limited to 30°.
        assert!((turn_toward(0.0, PI / 2.0, PI / 6.0) - PI / 6.0).abs() < 1e-9);
        // Across the wrap: from +170° toward -170° is +20° (short way), not -340°.
        let h = turn_toward(170f64.to_radians(), (-170f64).to_radians(), 90f64.to_radians());
        assert!((h - (-170f64).to_radians()).abs() < 1e-9, "h={h}");
        // Within max_delta → reaches desired exactly (normalized).
        let h = turn_toward(0.0, 0.3, 1.0);
        assert!((h - 0.3).abs() < 1e-9);
    }
}

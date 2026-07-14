import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, PhysicalPosition, LogicalSize } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { buildSpark } from "./spark.js";

const stage = document.getElementById("stage");
stage.replaceChildren(buildSpark());

document.body.dataset.mood = "idle";

await listen("buddy://mood", (e) => {
  document.body.dataset.mood = e.payload;
});

const win = getCurrentWindow();

// Follow the user across every Space / virtual desktop, not just the one the
// window was created on. (Overlaying another app's native fullscreen is a
// separate, harder macOS behavior — see docs.)
await win.setVisibleOnAllWorkspaces(true);

// Restore saved position
const saved = await invoke("load_position");
if (saved) await win.setPosition(new PhysicalPosition(saved[0], saved[1]));

// Persist on move
await win.onMoved(({ payload }) => {
  invoke("save_position", { x: payload.x, y: payload.y });
});

const card = document.getElementById("card");
let cardOpen = false;
const MOOD = () => document.body.dataset.mood;

// Build the card body from a list of StoredEvents (safe DOM, no innerHTML).
function renderCard(events) {
  card.replaceChildren();
  const head = document.createElement("div");
  head.className = "card-head";
  head.textContent = `mood: ${MOOD()}`;
  card.appendChild(head);
  if (events.length) {
    for (const s of events) {
      const row = document.createElement("div");
      row.className = "row";
      row.textContent = s.event.detail
        ? `${s.event.type} — ${s.event.detail}`
        : s.event.type;
      card.appendChild(row);
    }
  } else {
    const row = document.createElement("div");
    row.className = "row muted";
    row.textContent = "no activity yet";
    card.appendChild(row);
  }
}

async function onSparkClick() {
  if (cardOpen) return closeCard();
  cardOpen = true;
  renderCard(await invoke("recent_events", { n: 5 }));
  await win.setSize(new LogicalSize(300, 260));
  card.hidden = false;
}

async function closeCard() {
  card.hidden = true;
  cardOpen = false;
  await win.setSize(new LogicalSize(160, 160));
}

// Live-refresh the activity card when a new event arrives while it's open,
// so the buddy feels reactive rather than a snapshot frozen at click time.
await listen("buddy://event", async () => {
  if (cardOpen) renderCard(await invoke("recent_events", { n: 5 }));
});

// Click-away: clicking outside the card (and not on the spark) closes it.
document.addEventListener("mousedown", (e) => {
  if (cardOpen && !card.contains(e.target) && !spark.contains(e.target)) closeCard();
});

// Drag vs click: a movement past a small threshold while pressed starts an OS
// window drag; a press with no such movement is treated as a click.
let pressed = false;
let dragged = false;
let startX = 0;
let startY = 0;
const DRAG_THRESHOLD = 4; // px
const spark = document.getElementById("spark");

spark.addEventListener("mousedown", (e) => {
  pressed = true;
  dragged = false;
  startX = e.clientX;
  startY = e.clientY;
});

// Listen on window (not the small spark element) so fast drags that leave the
// spark bounds are still detected.
window.addEventListener("mousemove", (e) => {
  if (!pressed || dragged) return;
  if (
    Math.abs(e.clientX - startX) > DRAG_THRESHOLD ||
    Math.abs(e.clientY - startY) > DRAG_THRESHOLD
  ) {
    dragged = true;
    win.startDragging();
  }
});

window.addEventListener("mouseup", () => {
  if (pressed && !dragged) onSparkClick();
  pressed = false;
});

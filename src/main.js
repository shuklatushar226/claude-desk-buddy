import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, PhysicalPosition, LogicalSize } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { buildSpark } from "./spark.js";

const stage = document.getElementById("stage");
stage.innerHTML = "";
stage.appendChild(buildSpark());

document.body.dataset.mood = "idle";

await listen("buddy://mood", (e) => {
  document.body.dataset.mood = e.payload;
});

const win = getCurrentWindow();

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

async function onSparkClick() {
  if (cardOpen) return closeCard();
  const events = await invoke("recent_events", { n: 5 });
  card.innerHTML =
    `<div class="card-head">mood: ${MOOD()}</div>` +
    (events.length
      ? events.map((s) => `<div class="row">${s.event.type}${s.event.detail ? " — " + s.event.detail : ""}</div>`).join("")
      : `<div class="row muted">no activity yet</div>`);
  await win.setSize(new LogicalSize(300, 260));
  card.hidden = false;
  cardOpen = true;
}

async function closeCard() {
  card.hidden = true;
  cardOpen = false;
  await win.setSize(new LogicalSize(160, 160));
}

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

import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, PhysicalPosition } from "@tauri-apps/api/window";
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

function onSparkClick() {}

// Drag vs click: dragging starts once the pointer moves while pressed.
let pressed = false;
let dragged = false;
const spark = document.getElementById("spark");
spark.addEventListener("mousedown", () => {
  pressed = true;
  dragged = false;
});
spark.addEventListener("mousemove", () => {
  if (pressed && !dragged) {
    dragged = true;
    win.startDragging();
  }
});
window.addEventListener("mouseup", () => {
  if (pressed && !dragged) onSparkClick(); // defined in Task 8
  pressed = false;
});

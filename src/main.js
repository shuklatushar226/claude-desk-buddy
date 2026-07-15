import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { buildSpark } from "./spark.js";

const stage = document.getElementById("stage");
stage.replaceChildren(buildSpark());

document.body.dataset.mood = "idle";

await listen("buddy://mood", (e) => {
  document.body.dataset.mood = e.payload;
});

const win = getCurrentWindow();

// Persist on move
await win.onMoved(({ payload }) => {
  invoke("save_position", { x: payload.x, y: payload.y });
});

const card = document.getElementById("card");
let cardOpen = false;
const MOOD = () => document.body.dataset.mood;

const ROW_CAP = 6;
let refreshTimer = null;
let ageTimer = null;

function fmtAge(ms) {
  const sec = Math.floor(ms / 1000);
  if (sec < 60) return `${sec}s`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}m`;
  return `${Math.floor(min / 60)}h`;
}

// The card speaks the unified Severity vocabulary (beckon/alert/active/good/info).
// Non-Claude channels (git/battery) carry their human line in `activity`.
function lineFor(s) {
  if (s.source !== "claude") return s.activity || "—";
  if (s.status === "beckon") return s.pending || "needs you";
  if (s.status === "alert") return (s.error || "failed").split("\n")[0];
  if (s.status === "active") return s.activity || "working…";
  if (s.status === "good") return "done";
  return s.activity || "idle";
}

// Build the card from the worst-first fleet roster (safe DOM, no innerHTML).
function renderCard(roster) {
  card.replaceChildren();
  // Idle Claude sessions collapse into the census (no row). Board-only channels
  // (git/battery) are also "info" but belong to another source — keep those.
  const rows = roster.filter((s) => !(s.source === "claude" && s.status === "info"));
  if (!roster.length) {
    const r = document.createElement("div");
    r.className = "row muted";
    r.textContent = "All quiet · 0 active";
    card.appendChild(r);
    return;
  }
  const shown = rows.slice(0, ROW_CAP);
  if (!shown.length) {
    const r = document.createElement("div");
    r.className = "row muted";
    r.textContent = "All quiet";
    card.appendChild(r);
  }
  shown.forEach((s, i) => {
    const row = document.createElement("div");
    row.className = i === 0 ? "row hero" : "row";
    const dot = document.createElement("span");
    dot.className = `dot ${s.status}`;
    row.appendChild(dot);
    // Tag non-Claude rows with a small source badge (git/battery/…).
    if (s.source && s.source !== "claude") {
      const badge = document.createElement("span");
      badge.className = `badge ${s.source}`;
      badge.textContent = s.source;
      row.appendChild(badge);
    }
    const repo = document.createElement("span");
    repo.className = "repo";
    repo.textContent = s.repo || "—";
    row.appendChild(repo);
    const line = document.createElement("span");
    line.className = "line";
    line.textContent = lineFor(s);
    row.appendChild(line);
    // Active (working) rows omit an age; everything else shows how long it's waited.
    if (s.status !== "active") {
      const age = document.createElement("span");
      age.className = "age";
      age.textContent = fmtAge(s.age_ms);
      row.appendChild(age);
    }
    card.appendChild(row);
    if (s.status === "beckon") {
      const qrow = document.createElement("div");
      qrow.className = "qrow";
      const btn = document.createElement("button");
      btn.className = "go";
      btn.textContent = "Go →";
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        invoke("beeline_session", { key: s.key });
      });
      qrow.appendChild(btn);
      card.appendChild(qrow);
    }
  });
  // Census counts the Claude fleet (idle sessions live here, not as rows); the
  // repo count is drawn from Claude sessions, not the git/battery channels.
  let working = 0, done = 0, idle = 0;
  const repos = new Set();
  for (const s of roster) {
    if (s.source !== "claude") continue;
    if (s.status === "active") working++;
    else if (s.status === "good") done++;
    else if (s.status === "info") idle++;
    if (s.repo) repos.add(s.repo);
  }
  const moreWaiting = rows
    .slice(ROW_CAP)
    .filter((s) => s.status === "beckon" || s.status === "alert").length;
  const parts = [];
  if (moreWaiting) parts.push(`+${moreWaiting} more waiting`);
  if (working) parts.push(`${working} working`);
  if (idle) parts.push(`${idle} idle`);
  if (done) parts.push(`${done} done`);
  parts.push(`${repos.size} repo${repos.size === 1 ? "" : "s"}`);
  const census = document.createElement("div");
  census.className = "census";
  census.textContent = parts.join(" · ");
  card.appendChild(census);
}

async function onSparkClick() {
  if (cardOpen) return closeCard();
  cardOpen = true;
  renderCard(await invoke("fleet_roster"));
  await win.setSize(new LogicalSize(300, 260));
  card.hidden = false;
  // Tick ages / dim decayed rows while open, even with no new event.
  ageTimer = setInterval(async () => {
    if (cardOpen) renderCard(await invoke("fleet_roster"));
  }, 3000);
}

async function closeCard() {
  clearInterval(ageTimer);
  clearTimeout(refreshTimer);
  card.hidden = true;
  cardOpen = false;
  await win.setSize(new LogicalSize(160, 160));
}

// A click on a beckoning spark beelines you to the blocked terminal (and
// acknowledges it); otherwise it opens the activity card.
async function handleSparkClick() {
  // If exactly one agent is beckoning, one click jumps straight to it; if
  // several are, open the roster so you can choose which to handle.
  if (MOOD() === "beckon") {
    const roster = await invoke("fleet_roster");
    const beckons = roster.filter((s) => s.status === "beckon").length;
    if (beckons === 1) {
      const went = await invoke("beeline_worst");
      if (went) return;
    }
  }
  onSparkClick();
}

// Live-refresh the roster when events arrive while the card is open, debounced
// so a burst of hook events doesn't thrash the render.
await listen("buddy://event", () => {
  if (!cardOpen) return;
  clearTimeout(refreshTimer);
  refreshTimer = setTimeout(async () => {
    if (cardOpen) renderCard(await invoke("fleet_roster"));
  }, 200);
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
  if (pressed && !dragged) handleSparkClick();
  pressed = false;
});

import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { buildCharacter, characterPreview, CHARACTERS } from "./characters.js";

const stage = document.getElementById("stage");
const win = getCurrentWindow();

document.body.dataset.mood = "idle";

// Mount the character the user has selected (level-gated in the picker), and tint
// the neutral state with their accent. Falls back to Spark if config is unavailable.
let currentCharacter = "spark";
let cfg0 = {};
try {
  cfg0 = await invoke("get_config");
} catch {}
document.documentElement.style.setProperty("--accent", cfg0.accent || "#d97757");
currentCharacter = cfg0.character_id in CHARACTERS ? cfg0.character_id : "spark";
stage.replaceChildren(buildCharacter(currentCharacter));

function mountCharacter(id) {
  currentCharacter = id in CHARACTERS ? id : "spark";
  stage.replaceChildren(buildCharacter(currentCharacter));
}

await listen("buddy://mood", (e) => {
  document.body.dataset.mood = e.payload;
});

// Persist on move
await win.onMoved(({ payload }) => {
  invoke("save_position", { x: payload.x, y: payload.y });
});

const card = document.getElementById("card");
const panel = document.getElementById("panel");
const levelupEl = document.getElementById("levelup");
let cardOpen = false;
let panelOpen = false;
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
  // Idle Claude sessions collapse into the census; board-only channels stay.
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
  // Census from the FULL roster (Claude fleet only; channels are their own rows).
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

// A click on a beckoning pet beelines to the blocked terminal; otherwise the card.
async function handleSparkClick() {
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

// --- Character & Level panel (double-click the pet, or the tray item) ---------
async function openPanel() {
  if (cardOpen) await closeCard();
  panelOpen = true;
  await renderPanel();
  await win.setSize(new LogicalSize(320, 360));
  panel.hidden = false;
}

async function closePanel() {
  panelOpen = false;
  panel.hidden = true;
  await win.setSize(new LogicalSize(160, 160));
}

async function renderPanel() {
  const [cfg, prog] = await Promise.all([invoke("get_config"), invoke("get_progress")]);
  const accent = cfg.accent || "#d97757";
  currentCharacter = cfg.character_id in CHARACTERS ? cfg.character_id : "spark";
  panel.replaceChildren();

  const head = document.createElement("div");
  head.className = "panel-head";
  const badge = document.createElement("span");
  badge.className = "level-badge";
  badge.textContent = `Lv ${prog.level}`;
  const title = document.createElement("span");
  title.className = "panel-title";
  title.textContent = CHARACTERS[currentCharacter]?.name || "Spark";
  head.append(badge, title);
  panel.appendChild(head);

  const bar = document.createElement("div");
  bar.className = "pbar";
  const fill = document.createElement("div");
  fill.className = "pbar-fill";
  const pct = prog.maxed ? 100 : prog.span ? Math.round((prog.into_level / prog.span) * 100) : 0;
  fill.style.width = `${pct}%`;
  bar.appendChild(fill);
  panel.appendChild(bar);

  const plabel = document.createElement("div");
  plabel.className = "pbar-label";
  plabel.textContent = prog.maxed
    ? `Level ${prog.level} · MAX`
    : `Level ${prog.level} · ${prog.to_next} session${prog.to_next === 1 ? "" : "s"} to Level ${prog.level + 1}`;
  panel.appendChild(plabel);

  const grid = document.createElement("div");
  grid.className = "grid";
  for (const [id, c] of Object.entries(CHARACTERS)) {
    const unlocked = prog.level >= c.unlockLevel;
    const cell = document.createElement("button");
    cell.className = "cell";
    if (!unlocked) cell.classList.add("locked");
    if (id === currentCharacter) cell.classList.add("current");
    cell.disabled = !unlocked;
    cell.appendChild(characterPreview(id, accent));
    const label = document.createElement("span");
    label.className = "cell-name";
    label.textContent = unlocked ? c.name : `Lv ${c.unlockLevel}`;
    cell.appendChild(label);
    if (unlocked) {
      cell.addEventListener("click", (e) => {
        e.stopPropagation();
        pickCharacter(id);
      });
    }
    grid.appendChild(cell);
  }
  panel.appendChild(grid);
}

async function pickCharacter(id) {
  // Read-modify-write so we don't clobber mute/snooze/other settings.
  const cfg = await invoke("get_config");
  cfg.character_id = id;
  cfg.pet_name = CHARACTERS[id]?.name || cfg.pet_name;
  await invoke("set_config", { config: cfg });
  mountCharacter(id);
  await renderPanel();
}

let levelupTimer = null;
function showLevelUp(level) {
  if (panelOpen) renderPanel();
  document.body.classList.add("levelup");
  setTimeout(() => document.body.classList.remove("levelup"), 1500);
  // Derive any newly-unlocked character from the registry (backend is art-agnostic).
  const unlocked = Object.values(CHARACTERS).find((c) => c.unlockLevel === level);
  levelupEl.textContent = unlocked ? `Level ${level} — unlocked ${unlocked.name}!` : `Level ${level}!`;
  levelupEl.hidden = false;
  clearTimeout(levelupTimer);
  levelupTimer = setTimeout(() => { levelupEl.hidden = true; }, 4000);
}

await listen("buddy://levelup", (e) => showLevelUp(e.payload));
await listen("buddy://open-panel", () => (panelOpen ? closePanel() : openPanel()));

// Live-refresh the roster when events arrive while the card is open, debounced.
await listen("buddy://event", () => {
  if (!cardOpen) return;
  clearTimeout(refreshTimer);
  refreshTimer = setTimeout(async () => {
    if (cardOpen) renderCard(await invoke("fleet_roster"));
  }, 200);
});

// Click-away: clicking outside the card / panel (and not on the pet) closes it.
document.addEventListener("mousedown", (e) => {
  if (cardOpen && !card.contains(e.target) && !stage.contains(e.target)) closeCard();
  if (panelOpen && !panel.contains(e.target) && !stage.contains(e.target)) closePanel();
});

// Drag vs click on the pet. Interaction is bound to #stage (not the character node)
// so it survives character swaps. Single-click = card; double-click = the
// character/level panel (single deferred so a double can pre-empt it); drag = move.
let pressed = false;
let dragged = false;
let startX = 0;
let startY = 0;
let clickTimer = null;
let lastUp = 0;
const DRAG_THRESHOLD = 4;

stage.addEventListener("mousedown", (e) => {
  pressed = true;
  dragged = false;
  startX = e.clientX;
  startY = e.clientY;
});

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
  if (pressed && !dragged) {
    const now = Date.now();
    if (now - lastUp < 250) {
      clearTimeout(clickTimer);
      clickTimer = null;
      lastUp = 0;
      panelOpen ? closePanel() : openPanel();
    } else {
      lastUp = now;
      clearTimeout(clickTimer);
      clickTimer = setTimeout(() => {
        clickTimer = null;
        handleSparkClick();
      }, 250);
    }
  }
  pressed = false;
});

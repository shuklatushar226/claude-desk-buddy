import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { buildCharacter, characterPreview, CHARACTERS } from "./characters.js";

const stage = document.getElementById("stage");
const panel = document.getElementById("panel");
const levelupEl = document.getElementById("levelup");
const bubble = document.getElementById("bubble");
const win = getCurrentWindow();

document.body.dataset.mood = "idle";

// --- mount the configured character + accent ---------------------------------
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

await win.onMoved(({ payload }) => {
  invoke("save_position", { x: payload.x, y: payload.y });
});

let panelOpen = false;
let refreshTimer = null;
let batteryTimer = null;
let batteryEl = null;
let activityEl = null;
const MOOD = () => document.body.dataset.mood;
const ROW_CAP = 6;

// --- small DOM helpers -------------------------------------------------------
const SVGNS = "http://www.w3.org/2000/svg";
function svgEl(tag, attrs) {
  const n = document.createElementNS(SVGNS, tag);
  for (const k in attrs) n.setAttribute(k, attrs[k]);
  return n;
}
function div(cls, text) {
  const d = document.createElement("div");
  if (cls) d.className = cls;
  if (text != null) d.textContent = text;
  return d;
}
function sectionHead(text) {
  return div("section-head", text);
}
function fmtAge(ms) {
  const sec = Math.floor(ms / 1000);
  if (sec < 60) return `${sec}s`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}m`;
  return `${Math.floor(min / 60)}h`;
}

// --- hero (character + level + progress + close) -----------------------------
function renderHero(cfg, prog) {
  const hero = div("hero");
  const closeBtn = document.createElement("button");
  closeBtn.className = "close-btn";
  closeBtn.textContent = "✕";
  closeBtn.setAttribute("aria-label", "Close");
  closeBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    closePanel();
  });
  hero.appendChild(closeBtn);

  const pet = div("hero-pet");
  pet.appendChild(characterPreview(currentCharacter, cfg.accent || "#d97757"));
  hero.appendChild(pet);

  const info = div("hero-info");
  const nameRow = div("hero-namerow");
  nameRow.appendChild(div("hero-name", CHARACTERS[currentCharacter]?.name || "Spark"));
  nameRow.appendChild(div("level-badge", `Lv ${prog.level}`));
  info.appendChild(nameRow);

  const bar = div("pbar");
  const fill = div("pbar-fill");
  const pct = prog.maxed ? 100 : prog.span ? Math.round((prog.into_level / prog.span) * 100) : 0;
  fill.style.width = `${pct}%`;
  bar.appendChild(fill);
  info.appendChild(bar);
  info.appendChild(
    div(
      "pbar-label",
      prog.maxed
        ? `Level ${prog.level} · MAX`
        : `${prog.to_next} session${prog.to_next === 1 ? "" : "s"} to Level ${prog.level + 1}`,
    ),
  );
  hero.appendChild(info);
  return hero;
}

// --- battery rings -----------------------------------------------------------
function iconFor(kind) {
  return (
    { mac: "💻", mouse: "🖱️", keyboard: "⌨️", trackpad: "🖲️", airpods: "🎧", watch: "⌚", bluetooth: "🔵" }[kind] ||
    "🔋"
  );
}
function shortName(b) {
  if (b.kind === "mac") return "Mac";
  return b.name.replace(/^Magic /, "").slice(0, 12);
}
function ringEl(bat) {
  const pct = Math.max(0, Math.min(100, bat.percent));
  const color = pct > 50 ? "#3fb950" : pct > 20 ? "#e3b341" : "#e5484d";
  const R = 21;
  const C = 2 * Math.PI * R;

  const ring = div("ring");
  const disc = div("ring-disc");
  if (bat.charging) disc.classList.add("charging");
  const svg = svgEl("svg", { viewBox: "0 0 54 54", class: "ring-svg" });
  svg.appendChild(svgEl("circle", { class: "ring-track", cx: 27, cy: 27, r: R }));
  const fg = svgEl("circle", { class: "ring-fg", cx: 27, cy: 27, r: R });
  fg.setAttribute("stroke", color);
  fg.setAttribute("stroke-dasharray", C.toFixed(1));
  fg.setAttribute("stroke-dashoffset", (C * (1 - pct / 100)).toFixed(1));
  svg.appendChild(fg);
  disc.appendChild(svg);

  const center = div("ring-center");
  center.appendChild(div("ring-icon", iconFor(bat.kind)));
  center.appendChild(div("ring-pct", `${bat.charging ? "⚡" : ""}${pct}%`));
  disc.appendChild(center);
  ring.appendChild(disc);
  ring.appendChild(div("ring-name", shortName(bat)));
  return ring;
}
async function refreshBattery() {
  let bats = [];
  try {
    bats = await invoke("get_batteries");
  } catch {}
  if (!panelOpen || !batteryEl) return;
  if (!bats.length) {
    batteryEl.replaceChildren(div("row muted", "No battery devices"));
    return;
  }
  batteryEl.replaceChildren(...bats.map(ringEl));
}

// --- Claude usage (from ~/.claude/stats-cache.json) --------------------------
function fmtNum(n) {
  if (n >= 1e9) return (n / 1e9).toFixed(n >= 1e10 ? 0 : 1) + "B";
  if (n >= 1e6) return (n / 1e6).toFixed(n >= 1e7 ? 0 : 1) + "M";
  if (n >= 1e3) return (n / 1e3).toFixed(n >= 1e4 ? 0 : 1) + "k";
  return String(n);
}
function prettyModel(id) {
  if (!id) return "";
  const m = id.toLowerCase();
  const fam = ["opus", "sonnet", "haiku", "fable"].find((f) => m.includes(f));
  if (!fam) return id.split("/").pop().slice(0, 16);
  const ver = id.match(/(\d+)-(\d+)/)?.[0].replace("-", ".") || id.match(/-(\d+)(?:\b|$)/)?.[1] || "";
  return `${fam[0].toUpperCase()}${fam.slice(1)} ${ver}`.trim();
}
function statTile(value, label) {
  const t = div("stat-tile");
  t.appendChild(div("stat-value", fmtNum(value)));
  t.appendChild(div("stat-label", label));
  return t;
}
function sparkline(vals) {
  const wrap = div("spark");
  const list = vals && vals.length ? vals : [0];
  const max = Math.max(1, ...list);
  for (const v of list) {
    const bar = div("spark-bar");
    bar.style.height = `${Math.max(3, Math.round((v / max) * 100))}%`;
    wrap.appendChild(bar);
  }
  return wrap;
}
function renderUsage(u) {
  const box = div("usage");
  if (!u || !u.today_date) {
    box.appendChild(div("row muted", "No Claude usage data yet"));
    return box;
  }
  const tiles = div("stat-tiles");
  tiles.append(statTile(u.sessions, "sessions"), statTile(u.messages, "messages"), statTile(u.tools, "tool calls"));
  box.appendChild(tiles);
  box.appendChild(sparkline(u.spark));
  const parts = [];
  if (u.top_model) parts.push(prettyModel(u.top_model));
  parts.push(`${fmtNum(u.tokens)} tok today`);
  parts.push(`${fmtNum(u.week_tokens)} · 7d`);
  if (u.stale) parts.push(`as of ${u.as_of}`);
  box.appendChild(div("usage-caption", parts.join(" · ")));
  return box;
}

// --- daily recap (dev journal) -----------------------------------------------
function renderRecap(r) {
  const box = div("recap");
  if (!r || !r.summary) return box;
  box.appendChild(div("recap-summary", r.summary));
  const bits = [];
  if (r.commits) bits.push(`${r.commits} commit${r.commits === 1 ? "" : "s"} today`);
  if (r.repos && r.repos.length) bits.push(r.repos.slice(0, 4).join(", "));
  if (bits.length) box.appendChild(div("recap-repos", bits.join(" · ")));
  const btn = document.createElement("button");
  btn.className = "copybtn";
  btn.textContent = "Copy for standup";
  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    copyRecap(r, btn);
  });
  box.appendChild(btn);
  return box;
}
function recapMarkdown(r) {
  const lines = [`**Today**${r.date ? ` (${r.date})` : ""}`, r.summary];
  lines.push(`- ${r.sessions} sessions · ${r.messages} messages · ${r.tools} tool calls`);
  if (r.commits) lines.push(`- ${r.commits} commits across ${r.repos.join(", ")}`);
  if (r.flow_min >= 15) lines.push(`- longest flow: ${r.flow_min} min`);
  return lines.join("\n");
}
async function copyRecap(r, btn) {
  const md = recapMarkdown(r);
  try {
    await navigator.clipboard.writeText(md);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = md;
    document.body.appendChild(ta);
    ta.select();
    try {
      document.execCommand("copy");
    } catch {}
    ta.remove();
  }
  const old = btn.textContent;
  btn.textContent = "Copied ✓";
  setTimeout(() => (btn.textContent = old), 1500);
}

// --- activity (fleet roster, folded in from the old card) --------------------
function lineFor(s) {
  if (s.source !== "claude") return s.activity || "—";
  if (s.status === "beckon") return s.pending || "needs you";
  if (s.status === "alert") return (s.error || "failed").split("\n")[0];
  if (s.status === "active") return s.activity || "working…";
  if (s.status === "good") return "done";
  return s.activity || "idle";
}
function renderActivity(roster) {
  const box = div("activity");
  const rows = roster.filter((s) => !(s.source === "claude" && s.status === "info"));
  if (!roster.length) {
    box.appendChild(div("row muted", "All quiet · nothing running"));
    return box;
  }
  const shown = rows.slice(0, ROW_CAP);
  if (!shown.length) box.appendChild(div("row muted", "All quiet"));
  shown.forEach((s, i) => {
    const row = div(i === 0 ? "row hero-row" : "row");
    row.appendChild(Object.assign(document.createElement("span"), { className: `dot ${s.status}` }));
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
    box.appendChild(row);
    if (s.status === "beckon") {
      const qrow = div("qrow");
      const btn = document.createElement("button");
      btn.className = "go";
      btn.textContent = "Go →";
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        invoke("beeline_session", { key: s.key });
      });
      qrow.appendChild(btn);
      box.appendChild(qrow);
    }
  });
  let working = 0, done = 0, idle = 0;
  const repos = new Set();
  for (const s of roster) {
    if (s.source !== "claude") continue;
    if (s.status === "active") working++;
    else if (s.status === "good") done++;
    else if (s.status === "info") idle++;
    if (s.repo) repos.add(s.repo);
  }
  const moreWaiting = rows.slice(ROW_CAP).filter((s) => s.status === "beckon" || s.status === "alert").length;
  const parts = [];
  if (moreWaiting) parts.push(`+${moreWaiting} more waiting`);
  if (working) parts.push(`${working} working`);
  if (idle) parts.push(`${idle} idle`);
  if (done) parts.push(`${done} done`);
  parts.push(`${repos.size} repo${repos.size === 1 ? "" : "s"}`);
  box.appendChild(div("census", parts.join(" · ")));
  return box;
}
async function refreshActivity() {
  if (!panelOpen || !activityEl) return;
  const roster = await invoke("fleet_roster");
  const fresh = renderActivity(roster);
  activityEl.replaceWith(fresh);
  activityEl = fresh;
}

// --- character grid ----------------------------------------------------------
function renderCharacters(cfg, prog) {
  const grid = div("grid");
  const accent = cfg.accent || "#d97757";
  for (const [id, c] of Object.entries(CHARACTERS)) {
    const unlocked = prog.level >= c.unlockLevel;
    const cell = document.createElement("button");
    cell.className = "cell";
    if (!unlocked) cell.classList.add("locked");
    if (id === currentCharacter) cell.classList.add("current");
    cell.disabled = !unlocked;
    cell.appendChild(characterPreview(id, accent));
    cell.appendChild(div("cell-name", unlocked ? c.name : `Lv ${c.unlockLevel}`));
    if (unlocked) {
      cell.addEventListener("click", (e) => {
        e.stopPropagation();
        pickCharacter(id);
      });
    }
    grid.appendChild(cell);
  }
  return grid;
}
async function pickCharacter(id) {
  const cfg = await invoke("get_config");
  cfg.character_id = id;
  cfg.pet_name = CHARACTERS[id]?.name || cfg.pet_name;
  await invoke("set_config", { config: cfg });
  mountCharacter(id);
  renderPanel();
}

// --- the one panel -----------------------------------------------------------
async function renderPanel() {
  const [cfg, prog, roster, usage, recap] = await Promise.all([
    invoke("get_config"),
    invoke("get_progress"),
    invoke("fleet_roster"),
    invoke("get_usage"),
    invoke("get_recap"),
  ]);
  panel.replaceChildren();
  panel.appendChild(renderHero(cfg, prog));

  panel.appendChild(sectionHead("Today"));
  panel.appendChild(renderRecap(recap));
  panel.appendChild(renderUsage(usage));

  panel.appendChild(sectionHead("Battery"));
  batteryEl = div("rings");
  batteryEl.appendChild(div("row muted", "Reading…"));
  panel.appendChild(batteryEl);

  panel.appendChild(sectionHead("Activity"));
  activityEl = renderActivity(roster);
  panel.appendChild(activityEl);

  panel.appendChild(sectionHead("Characters"));
  panel.appendChild(renderCharacters(cfg, prog));

  refreshBattery();
}

async function openPanel() {
  if (panelOpen) return;
  panelOpen = true;
  await renderPanel();
  await win.setSize(new LogicalSize(360, 460));
  panel.hidden = false;
  batteryTimer = setInterval(refreshBattery, 20000);
}

async function closePanel() {
  panelOpen = false;
  clearInterval(batteryTimer);
  clearTimeout(refreshTimer);
  panel.hidden = true;
  await win.setSize(new LogicalSize(160, 160));
}

// A click on a beckoning pet beelines to the blocked terminal; otherwise it opens
// the unified panel.
async function handleClick() {
  if (panelOpen) return closePanel();
  if (MOOD() === "beckon") {
    const roster = await invoke("fleet_roster");
    if (roster.filter((s) => s.status === "beckon").length === 1) {
      if (await invoke("beeline_worst")) return;
    }
  }
  openPanel();
}

// --- level-up feedback -------------------------------------------------------
let levelupTimer = null;
function showLevelUp(level) {
  if (panelOpen) renderPanel();
  document.body.classList.add("levelup");
  setTimeout(() => document.body.classList.remove("levelup"), 1500);
  const unlocked = Object.values(CHARACTERS).find((c) => c.unlockLevel === level);
  levelupEl.textContent = unlocked ? `Level ${level} — unlocked ${unlocked.name}!` : `Level ${level}!`;
  levelupEl.hidden = false;
  clearTimeout(levelupTimer);
  levelupTimer = setTimeout(() => (levelupEl.hidden = true), 4000);
}

// --- speech bubbles (the pet talks) ------------------------------------------
// Backend emits buddy://say { kind, repo, count, mins }; the wording lives here so
// it's tunable without a recompile. Pick a phrase at random per kind.
const POOLS = {
  beckon: ["👀 {repo} needs you", "{repo}'s waiting on you 🙋", "yo — {repo} wants a word"],
  failure: ["💥 {repo} broke", "oof, {repo} failed", "{repo} hit a wall 🧱"],
  done: ["✅ {repo} done", "{repo} wrapped 🎀", "nice — {repo} finished"],
  fleet: ["🔥 {count} agents cooking", "{count} sessions at once 🤹", "busy — {count} running"],
  flow: ["🔥 {mins}-min flow, you're cooking", "{mins} min locked in 🎯", "deep in it — {mins} min"],
  morning: ["☀️ back at it!", "morning! ready when you are ☕", "let's go 🌅"],
  recap: ["📓 today's recap is ready", "want your day in review? 📓", "wrapped up? peek at today 📓"],
};
let bubbleTimer = null;
function phraseFor(p) {
  const pool = POOLS[p.kind];
  if (!pool) return "";
  return pool[Math.floor(Math.random() * pool.length)]
    .replaceAll("{repo}", p.repo || "a repo")
    .replaceAll("{count}", p.count)
    .replaceAll("{mins}", p.mins);
}
function say(p) {
  if (panelOpen) return; // don't cover an open panel
  const text = phraseFor(p);
  if (!text) return;
  bubble.textContent = text;
  bubble.hidden = false;
  bubble.classList.remove("pop");
  void bubble.offsetWidth; // restart the pop animation
  bubble.classList.add("pop");
  // A recap bubble is a one-tap shortcut into the panel.
  bubble.onclick = p.kind === "recap" ? () => { hideBubble(); openPanel(); } : null;
  bubble.style.cursor = p.kind === "recap" ? "pointer" : "default";
  win.setSize(new LogicalSize(300, 160));
  clearTimeout(bubbleTimer);
  bubbleTimer = setTimeout(hideBubble, 4500);
}
function hideBubble() {
  bubble.hidden = true;
  bubble.onclick = null;
  if (!panelOpen) win.setSize(new LogicalSize(160, 160));
}
await listen("buddy://say", (e) => say(e.payload));

await listen("buddy://levelup", (e) => showLevelUp(e.payload));
await listen("buddy://open-panel", () => (panelOpen ? closePanel() : openPanel()));
await listen("buddy://event", () => {
  if (!panelOpen) return;
  clearTimeout(refreshTimer);
  refreshTimer = setTimeout(refreshActivity, 200);
});

// Esc closes the panel.
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && panelOpen) closePanel();
});

// Click-away.
document.addEventListener("mousedown", (e) => {
  if (panelOpen && !panel.contains(e.target) && !stage.contains(e.target)) closePanel();
});

// Drag vs click on the pet, bound to #stage so it survives character swaps.
let pressed = false;
let dragged = false;
let startX = 0;
let startY = 0;
const DRAG_THRESHOLD = 4;

stage.addEventListener("mousedown", (e) => {
  pressed = true;
  dragged = false;
  startX = e.clientX;
  startY = e.clientY;
});

window.addEventListener("mousemove", (e) => {
  if (!pressed || dragged) return;
  if (Math.abs(e.clientX - startX) > DRAG_THRESHOLD || Math.abs(e.clientY - startY) > DRAG_THRESHOLD) {
    dragged = true;
    win.startDragging();
  }
});

window.addEventListener("mouseup", () => {
  if (pressed && !dragged) handleClick();
  pressed = false;
});

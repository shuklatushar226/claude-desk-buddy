// Character registry for the gamified pet. Each entry's build() returns an SVG
// that meets the mood CONTRACT: a root <svg id="spark">, one recolorable/scalable
// body #burst (a <path> or a <g> whose children inherit its fill), and one-or-more
// .eye shapes — all centered in a 0 0 100 100 viewBox. Meet the contract and every
// existing mood animation (bob / pulse / hop / droop / dim / beckon lean+wide-eyes)
// works on any character with zero CSS change (moods key off body[data-mood]).
//
// unlockLevel gates the character in the picker; the current level comes from the
// backend get_progress command. New characters are just more registry entries.

import { buildSpark } from "./spark.js";

const NS = "http://www.w3.org/2000/svg";

function el(tag, attrs, ...kids) {
  const n = document.createElementNS(NS, tag);
  for (const k in attrs) n.setAttribute(k, attrs[k]);
  for (const c of kids) if (c) n.appendChild(c);
  return n;
}

// Two round eyes (siblings of #burst so they keep their own dark fill and get the
// beckon wide-eye scale).
function eyes(pairs = [[42, 50], [58, 50]], r = 3.2) {
  return pairs.map(([cx, cy]) => el("circle", { class: "eye", cx, cy, r }));
}

// Assemble the contract SVG. `body` (path or <g>) becomes #burst; `behind` renders
// under it, eyes/`front` over it.
function make(body, { behind = [], eyeList = eyes() } = {}) {
  body.setAttribute("id", "burst");
  return el("svg", { id: "spark", viewBox: "0 0 100 100" }, ...behind, body, ...eyeList);
}

const path = (d) => el("path", { d });
const group = (...parts) => el("g", {}, ...parts);

// --- builders (each returns a fresh centered node) ---------------------------

function blob() {
  return make(
    path("M50 20 C73 20 82 39 82 56 C82 76 68 85 50 85 C32 85 18 76 18 56 C18 39 27 20 50 20 Z"),
    { eyeList: eyes([[42, 54], [58, 54]]) },
  );
}

function cat() {
  const body = group(
    path("M26 42 L20 14 L45 34 Z"),
    path("M74 42 L80 14 L55 34 Z"),
    el("ellipse", { cx: 50, cy: 58, rx: 30, ry: 27 }),
  );
  return make(body, { eyeList: eyes([[42, 56], [58, 56]]) });
}

function robot() {
  const body = group(
    el("rect", { x: 36, y: 16, width: 3, height: 14 }),
    el("circle", { cx: 37.5, cy: 15, r: 3 }),
    el("rect", { x: 61, y: 16, width: 3, height: 14 }),
    el("circle", { cx: 62.5, cy: 15, r: 3 }),
    el("rect", { x: 22, y: 28, width: 56, height: 52, rx: 14 }),
  );
  return make(body, { eyeList: eyes([[40, 52], [60, 52]], 3.6) });
}

function ghost() {
  return make(
    path("M22 54 C22 32 36 20 50 20 C64 20 78 32 78 54 L78 82 L70 76 L62 82 L54 76 L46 82 L38 76 L30 82 L22 76 Z"),
    { eyeList: eyes([[42, 50], [58, 50]]) },
  );
}

function fox() {
  const body = group(
    path("M24 46 L18 20 L42 38 Z"),
    path("M76 46 L82 20 L58 38 Z"),
    path("M50 84 C33 79 22 62 25 46 L41 40 L50 45 L59 40 L75 46 C78 62 67 79 50 84 Z"),
  );
  return make(body, { eyeList: eyes([[42, 54], [58, 54]], 3) });
}

function moon() {
  // A crescent = a big disc with an offset disc subtracted (fill-rule evenodd).
  const body = el("path", {
    "fill-rule": "evenodd",
    d: "M50 50 m -34 0 a 34 34 0 1 1 68 0 a 34 34 0 1 1 -68 0 Z M61 50 m -28 0 a 28 28 0 1 1 56 0 a 28 28 0 1 1 -56 0 Z",
  });
  // Eyes follow the inner curve of the crescent (classic moon-face).
  return make(body, { eyeList: eyes([[31, 40], [26, 56]], 2.8) });
}

function gem() {
  return make(path("M50 16 L74 40 L60 84 L40 84 L26 40 Z"), {
    eyeList: eyes([[43, 50], [57, 50]], 3),
  });
}

function dragon() {
  const body = group(
    path("M34 32 L28 14 L46 28 Z"),
    path("M66 32 L72 14 L54 28 Z"),
    path("M28 52 Q28 30 50 30 Q72 30 72 52 Q72 79 50 83 Q28 79 28 52 Z"),
  );
  return make(body, { eyeList: eyes([[42, 52], [58, 52]], 3.4) });
}

function nova() {
  return make(
    path("M50 12 L61 39 L90 39 L67 57 L76 86 L50 68 L24 86 L33 57 L10 39 L39 39 Z"),
    { eyeList: eyes([[43, 50], [57, 50]]) },
  );
}

function sovereign() {
  const body = group(
    path("M30 28 L30 12 L40 22 L50 6 L60 22 L70 12 L70 28 Z"),
    path("M50 30 C71 30 80 46 80 60 C80 79 66 87 50 87 C34 87 20 79 20 60 C20 46 29 30 50 30 Z"),
  );
  return make(body, { eyeList: eyes([[42, 60], [58, 60]]) });
}

export const CHARACTERS = {
  spark: { name: "Spark", unlockLevel: 1, build: buildSpark },
  blob: { name: "Blobby", unlockLevel: 2, build: blob },
  cat: { name: "Whiskers", unlockLevel: 3, build: cat },
  robot: { name: "Bolt", unlockLevel: 5, build: robot },
  ghost: { name: "Boo", unlockLevel: 8, build: ghost },
  fox: { name: "Rusty", unlockLevel: 12, build: fox },
  moon: { name: "Luna", unlockLevel: 20, build: moon },
  gem: { name: "Prism", unlockLevel: 35, build: gem },
  dragon: { name: "Ember", unlockLevel: 50, build: dragon },
  nova: { name: "Nova", unlockLevel: 75, build: nova },
  sovereign: { name: "Sovereign", unlockLevel: 100, build: sovereign },
};

const DEFAULT = "spark";

/// The live pet node for #stage — keeps its #spark/#burst/.eye ids so moods drive it.
export function buildCharacter(id) {
  return (CHARACTERS[id] ?? CHARACTERS[DEFAULT]).build();
}

/// A static icon for the picker grid: same art, but ids/classes stripped and fills
/// baked in so it neither collides with the live pet's ids nor reacts to moods.
export function characterPreview(id, accent) {
  const svg = buildCharacter(id);
  svg.removeAttribute("id");
  const body = svg.querySelector("#burst");
  if (body) {
    body.removeAttribute("id");
    body.setAttribute("fill", accent);
  }
  svg.querySelectorAll(".eye").forEach((n) => {
    n.classList.remove("eye");
    n.setAttribute("fill", "#1a1a1a");
  });
  return svg;
}

// Returns an SVG "spark": a Claude-style sunburst with two eyes.
export function buildSpark() {
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 100 100");
  svg.setAttribute("id", "spark");

  const burst = document.createElementNS(NS, "path");
  // 8-pointed star / sunburst
  burst.setAttribute("id", "burst");
  burst.setAttribute(
    "d",
    "M50 6 L58 38 L86 22 L64 46 L94 50 L64 54 L86 78 L58 62 L50 94 L42 62 L14 78 L36 54 L6 50 L36 46 L14 22 L42 38 Z"
  );
  svg.appendChild(burst);

  for (const cx of [42, 58]) {
    const eye = document.createElementNS(NS, "circle");
    eye.setAttribute("class", "eye");
    eye.setAttribute("cx", cx);
    eye.setAttribute("cy", 50);
    eye.setAttribute("r", 3.2);
    svg.appendChild(eye);
  }
  return svg;
}

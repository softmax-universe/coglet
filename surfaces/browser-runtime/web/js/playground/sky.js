// The hour and the weather of the playground's world.
import { clouds } from "./art.js";

// [hour, top of the sky, its foot, far hills, middle, near, how bright things are, stars]
const HOURS = [
  [0, "#070a18", "#1a2145", "#141b3c", "#152046", "#182a48", 0.55, 1],
  [5, "#0f1533", "#4a3b6b", "#232650", "#24305a", "#26405a", 0.62, 0.7],
  [6.5, "#4f6fb0", "#ffb99a", "#7f6f9f", "#5f7f86", "#55875f", 0.88, 0.1],
  [9, "#5fb2ec", "#d5f0f7", "#8dc3b6", "#76b67f", "#69ad5a", 1, 0],
  [15, "#56aaea", "#d9f2f2", "#8dc6b0", "#78ba7a", "#6bb158", 1, 0],
  [18, "#5a70b8", "#ffc08a", "#a07f95", "#748e74", "#648f50", 0.96, 0],
  [19.5, "#2a2a63", "#ee7f74", "#56406f", "#434c6c", "#3b5c55", 0.82, 0.25],
  [21, "#0d1230", "#403a70", "#232752", "#212f58", "#223e54", 0.64, 0.8],
  [24, "#070a18", "#1a2145", "#141b3c", "#152046", "#182a48", 0.55, 1],
];
const parts = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const between = (a, b, u) => typeof a === "number" ? a + (b - a) * u
  : `rgb(${parts(a).map((v, i) => Math.round(v + (parts(b)[i] - v) * u)).join(" ")})`;

export function paint(world, hour) {
  const next = Math.max(1, HOURS.findIndex(([at]) => at >= hour)), a = HOURS[next - 1], b = HOURS[next];
  const u = (hour - a[0]) / (b[0] - a[0]);
  ["--top", "--foot", "--far", "--mid", "--near", "--bright", "--stars"].forEach((name, i) =>
    world.style.setProperty(name, between(a[i + 1], b[i + 1], u)));
  // The sun is up from 6 to 20, the moon in between.
  const day = hour >= 6 && hour < 20, part = day ? (hour - 6) / 14 : ((hour + 4) % 24) / 10;
  world.style.setProperty("--orb-x", `${8 + part * 84}%`);
  world.style.setProperty("--orb-y", `${62 - Math.sin(part * Math.PI) * 50}%`);
  world.dataset.orb = day ? "sun" : "moon";
}

export const dayPart = (hour) => hour < 5 || hour >= 21 ? "night" : hour < 8 ? "early morning"
  : hour < 11 ? "morning" : hour < 15 ? "midday" : hour < 18 ? "afternoon" : "evening";

/** Stars and clouds, both of blocks. */
export function backdrop() {
  let seed = 7;
  const random = () => (seed = seed * 16807 % 2147483647) / 2147483647;
  const stars = Array.from({ length: 70 }, () => {
    const s = random() < 0.2 ? 5 : 3;
    return `<rect x="${(random() * 1440).toFixed()}" y="${(random() * 330).toFixed()}" width="${s}" height="${s}" style="animation-delay:-${(random() * 5).toFixed(1)}s"/>`;
  }).join("");
  return `<svg class="stars" viewBox="0 0 1440 620" preserveAspectRatio="xMidYMin slice" aria-hidden="true">${stars}</svg>
    <i class="orb"></i><svg class="clouds" viewBox="0 0 1440 620" preserveAspectRatio="xMidYMin slice" aria-hidden="true">${clouds}</svg>`;
}

export const WEATHERS = ["clear", "rain", "snow", "fireflies"];
/** Draws the weather over the world while there is any. */
export class Weather {
  #canvas; #kind = "clear"; #bits = []; #frame;
  #calm = matchMedia("(prefers-reduced-motion: reduce)");
  constructor(canvas) { this.#canvas = canvas; }
  set(kind) {
    this.#kind = kind;
    const count = { clear: 0, rain: 130, snow: 140, fireflies: 34 }[kind];
    this.#bits = Array.from({ length: count }, () => ({ x: Math.random(), y: Math.random(), z: 0.4 + Math.random() * 0.6, a: Math.random() * 7 }));
    cancelAnimationFrame(this.#frame);
    this.#draw(performance.now());
  }
  #draw(now, before = now) {
    const canvas = this.#canvas, scale = Math.min(2, devicePixelRatio), w = canvas.clientWidth, h = canvas.clientHeight;
    if (canvas.width !== Math.round(w * scale)) canvas.width = Math.round(w * scale);
    if (canvas.height !== Math.round(h * scale)) canvas.height = Math.round(h * scale);
    const g = canvas.getContext("2d"), dt = Math.min(0.05, (now - before) / 1000), t = now / 1000;
    g.setTransform(scale, 0, 0, scale, 0, 0);
    g.clearRect(0, 0, w, h);
    for (const bit of this.#bits) {
      const x = bit.x * w, y = bit.y * h;
      if (this.#kind === "rain") {
        bit.y += dt * 1.5 * bit.z; bit.x -= dt * 0.12;
        g.strokeStyle = `rgba(190,220,255,${0.5 * bit.z})`; g.lineWidth = 1.6 * bit.z;
        g.beginPath(); g.moveTo(x, y); g.lineTo(x - 3, y + 20 * bit.z); g.stroke();
      } else if (this.#kind === "snow") {
        bit.y += dt * 0.09 * bit.z; bit.x += Math.sin(t + bit.a) * dt * 0.012;
        g.fillStyle = `rgba(255,255,255,${0.9 * bit.z})`;
        const s = 6 * bit.z; g.fillRect(x, y, s, s); // Blocks, as everything in this sky.
      } else {
        const on = Math.max(0, Math.sin(t * 1.3 + bit.a)), px = x + Math.sin(t * 0.7 + bit.a) * 26, py = h * 0.45 + y * 0.5 + Math.cos(t * 0.9 + bit.a * 2) * 16;
        const glow = g.createRadialGradient(px, py, 0, px, py, 14);
        glow.addColorStop(0, `rgba(235,255,140,${on})`); glow.addColorStop(0.2, `rgba(220,255,110,${on * 0.5})`); glow.addColorStop(1, "rgba(220,255,110,0)");
        g.fillStyle = glow; g.fillRect(px - 14, py - 14, 28, 28);
      }
      bit.y = (bit.y + 1) % 1; bit.x = (bit.x + 1) % 1;
    }
    if (this.#bits.length && !this.#calm.matches) this.#frame = requestAnimationFrame((next) => this.#draw(next, now));
  }
}

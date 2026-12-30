// Draws one pose of Babybear on a 2D canvas as the Mac app does: the 3D head (clay.js),
// or where that cannot be drawn its flat "Plush" bear (BearPlush*.swift, and
// BearFaceFeatures.swift for the older eyes and effects). Shadow and effects are the same.
// Coordinates are those of its 360 x 360 design.
import { clay } from "./clay.js";
import { dark } from "./looks.js";

const { sin, cos, abs, max, min, PI } = Math;
const TAU = 2 * PI, RX = 112, RY = 100, INK = 0x24150e, OUTLINE = 0x2b1a12;
const clamp = (x, low = 0, high = 1) => max(low, min(high, x));
const rgba = (rgb, a = 1) => `rgba(${rgb >> 16 & 255},${rgb >> 8 & 255},${rgb & 255},${a})`;
const wobble = (n) => { const s = sin(n * 127.1) * 43758.5453; return s - Math.floor(s); };
/** Runs from 0 to 1 `rate` times a second, shifted by `phase`. */
const loop = (time, rate, phase = 0) => (time * rate + phase) % 1;

/** `rgb` lighter, up to white at 1, or darker, down to black at -1. */
const shade = (rgb, by) => [16, 8, 0].reduce((all, bits) => {
  const c = rgb >> bits & 255;
  return all | Math.round(c + (by > 0 ? 255 - c : c) * by) << bits;
}, 0);
/** The color of `role` in the chosen colors, or today's bear's own. */
const tone = (p, role, own, by = 0) => p.colors ? shade(p.colors[role], by) : own;
/** For lines that lie on the fur. */
const onFur = (p, own) => p.colors && dark(p.colors.main) ? p.colors.brow : own;

/** Run `body` and undo what it did to the canvas state. */
function scoped(g, body) { g.save(); body(); g.restore(); }
function fill(g, style, shape) { g.beginPath(); shape(); g.fillStyle = typeof style === "number" ? rgba(style) : style; g.fill(); }
function line(g, width, style, shape) {
  g.beginPath(); shape();
  Object.assign(g, { lineWidth: width, lineCap: "round", lineJoin: "round" });
  g.strokeStyle = typeof style === "number" ? rgba(style) : style;
  g.stroke();
}
const oval = (g, x, y, rx, ry, angle = 0) => g.ellipse(x, y, max(0.1, rx), max(0.1, ry), angle, 0, TAU);
const dot = (g, style, ...at) => fill(g, style, () => oval(g, ...at));
/** A gradient between two circles, `[x, y, radius]`. Stops are `[at, rgb, alpha]`. */
function radial(g, from, to, ...stops) {
  const gradient = g.createRadialGradient(...from, ...to);
  for (const [at, rgb, a = 1] of stops) gradient.addColorStop(at, rgba(rgb, a));
  return gradient;
}
function star(g, x, y, r, inner, points, turn = 0) {
  for (let i = 0; i < 2 * points; i++) {
    const a = turn + i * PI / points - PI / 2, k = i % 2 ? r * inner : r;
    g.lineTo(x + cos(a) * k, y + sin(a) * k);
  }
  g.closePath();
}
function heart(g, x, y, s, lobe = 0.9) {
  g.moveTo(x, y + s * 0.9);
  g.bezierCurveTo(x - s * 1.6, y - s * 0.1, x - s * lobe, y - s * 1.3, x, y - s * 0.45);
  g.bezierCurveTo(x + s * lobe, y - s * 1.3, x + s * 1.6, y - s * 0.1, x, y + s * 0.9);
}
function drop(g, x, y, up, down, wide, side) {
  g.moveTo(x, y - up);
  g.quadraticCurveTo(x + wide, y + side, x, y + down);
  g.quadraticCurveTo(x - wide, y + side, x, y - up);
}

/** Draw `pose` on the whole of a square canvas. */
export function draw(g, pose) {
  const size = g.canvas.width / 360;
  g.setTransform(size, 0, 0, size, 0, 0);
  g.clearRect(0, 0, 360, 360);
  const p = { ...pose, yaw: clamp(pose.yaw, -0.4, 0.4), mo: max(0, pose.mo), wide: max(0.2, pose.mw / 24) };
  for (const key of ["earDrop", "glow", "paw"]) p[key] = clamp(p[key]);
  // A zipped mouth stays shut and flat under the zip, and nothing goes into it.
  if (p.zip) {
    Object.assign(p, { mouth: "shape", mo: 0, mc: 0.05, wide: 0.7, mw: 17, tongue: 0 });
    p.fx = p.fx.filter((name) => !["tongueout", "popsicle", "book"].includes(name));
  }
  // A feature slides toward the side that the head turns to, and the far side gets narrower.
  p.across = (x) => x + p.yaw * 34 + (x * p.yaw > 0 ? -abs(x) * abs(p.yaw) * 0.25 : 0);
  dot(g, "rgba(0,0,0,.35)", 180 + p.hx * 0.5, 318, 96 * (1 - p.hy * 0.004), 12);
  // Drawn larger than it shows, for smooth edges.
  const solid = !p.appearance || p.appearance.legacy ? clay(p, min(360, g.canvas.width)) : undefined;
  if (solid) g.drawImage(solid, 0, 0, 360, 360);
  scoped(g, () => {
    g.translate(180 + p.hx, 192 + p.hy);
    g.rotate(p.rot * PI / 180);
    g.scale(p.sx * (1 - 0.6 * p.sq), p.sy * (1 + p.sq));
    if (!solid) plush(g, p);
    for (const name of p.fx) if (WORN[name]) scoped(g, () => { g.scale(0.9, 0.9); WORN[name](g, p); });
    if (p.zip) scoped(g, () => zip(g, p));
    if (p.paw > 0.01 && !solid) scoped(g, () => paw(g, p));
  });
  for (const name of p.fx) if (AROUND[name]) scoped(g, () => AROUND[name](g, p));
}

function plush(g, p) {
  const shape = !p.appearance?.legacy && p.appearance?.shape;
  if (shape) g.scale(shape[0], shape[1]);
  for (const side of [-1, 1]) ear(g, p, side);
  head(g, p);
  for (const side of [-1, 1]) {
    if (p.blush > 0) {
      const x = p.across(side * 70);
      dot(g, radial(g, [x, 28, 1], [x, 28, 22], [0, tone(p, "blush", 0xff6ea0), clamp(0.65 * p.blush)], [1, tone(p, "blush", 0xff6ea0), 0]), x, 28, 24, 16);
    }
  }
  for (const side of [-1, 1]) scoped(g, () => eye(g, p, side));
  for (const side of [-1, 1]) scoped(g, () => brow(g, p, side));
  mouth(g, p);
}

function ear(g, p, side) {
  scoped(g, () => {
    const earSize = p.appearance?.legacy ? 1 : p.appearance?.shape[2] ?? 1;
    g.scale(earSize, earSize);
    g.translate(side * 78, -72 + p.earDrop * 14);
    g.rotate((side < 0 ? p.earL : p.earR) * PI / 180 + side * 0.15 + side * p.earDrop * 0.5);
<<<<<<< d9cf4c731d26431f7625d64e301676557b582738
    dot(g, radial(g, [-side * 8, -12, 4], [0, 0, 42], [0, color(p, "ear", 0xc9935f)], [1, color(p, "main", 0x8f5d37)]), 0, -6, 38, 38);
    dot(g, radial(g, [0, -2, 2], [0, -4, 24], [0, color(p, "inner", 0xffc9bb)], [1, color(p, "inner", 0xe59a8a)]), 0, -4, 21, 21);
=======
    dot(g, radial(g, [-side * 8, -12, 4], [0, 0, 42], [0, tone(p, "ear", 0xc9935f, 0.1)], [1, tone(p, "ear", 0x8f5d37, -0.25)]), 0, -6, 38, 38);
    dot(g, radial(g, [0, -2, 2], [0, -4, 24], [0, tone(p, "inner", 0xffc9bb, 0.2)], [1, tone(p, "inner", 0xe59a8a)]), 0, -4, 21, 21);
>>>>>>> 094ab6f018a74c78b21cbfb41324c3b294f6f0a8
  });
}

function color(p, role, fallback) {
  return p.appearance && !p.appearance.legacy ? parseInt(p.appearance.colors[role].slice(1), 16) : fallback;
}

function head(g, p) {
<<<<<<< d9cf4c731d26431f7625d64e301676557b582738
  const fur = radial(g, [-38 + p.yaw * 20, -52, 10], [0, 0, RX * 1.15], [0, color(p, "light", 0xe3ad76)], [0.45, color(p, "main", 0xc08550)], [1, color(p, "main", 0x7f4f2c)]);
=======
  const fur = radial(g, [-38 + p.yaw * 20, -52, 10], [0, 0, RX * 1.15], [0, tone(p, "main", 0xe3ad76, 0.15)], [0.45, tone(p, "main", 0xc08550)], [1, tone(p, "main", 0x7f4f2c, -0.3)]);
>>>>>>> 094ab6f018a74c78b21cbfb41324c3b294f6f0a8
  fill(g, fur, () => {
    for (let i = 0; i < 120; i++) {
      const a = i / 120 * TAU, k = 1 + 0.012 * sin(a * 34) + 0.006 * sin(a * 13 + 1);
      g.lineTo(cos(a) * RX * k, sin(a) * RY * k);
    }
    g.closePath();
  });
  line(g, 1.2, rgba(0xffdcb4, 0.1), () => {
    const texture = p.appearance?.legacy ? undefined : p.appearance?.shape[3];
    for (let i = 0; i < (texture === "smooth" ? 0 : texture ? 40 : 70); i++) {
      const a = wobble(i) * TAU, r = 0.35 + 0.55 * wobble(i + 9), x = cos(a) * RX * r, y = sin(a) * RY * r;
      g.moveTo(x, y); g.lineTo(x + (texture === "cord" ? 0 : 2 * cos(a + 0.4)), y + 5);
      if (texture === "knit") { g.moveTo(x, y + 5); g.lineTo(x + 4, y); }
    }
  });
  dot(g, radial(g, [48, -42, 0], [48, -42, 150], [0, 0xffe6c8, 0], [0.72, 0xffe6c8, 0], [1, 0xffe6c8, 0.28]), 0, 0, RX, RY);
  if (p.glow) dot(g, radial(g, [-100, -100, 10], [-100, -100, 260], [0, 0xffe28c, 0.55 * p.glow], [1, 0xffe28c, 0]), 0, 0, RX, RY);
  const x = p.across(0) * 0.8;
<<<<<<< d9cf4c731d26431f7625d64e301676557b582738
  dot(g, radial(g, [x - 10, 24, 4], [x, 40, 58], [0, color(p, "muzzle", 0xfff0d8)], [1, color(p, "muzzle", 0xe8c79c)]), x, 42, 54, 39 + p.mo * 8);
  fill(g, color(p, "nose", 0x3b2418), () => {
=======
  dot(g, radial(g, [x - 10, 24, 4], [x, 40, 58], [0, tone(p, "muzzle", 0xfff0d8)], [1, tone(p, "muzzle", 0xe8c79c, -0.1)]), x, 42, 54, 39 + p.mo * 8);
  fill(g, tone(p, "nose", 0x3b2418), () => {
>>>>>>> 094ab6f018a74c78b21cbfb41324c3b294f6f0a8
    g.moveTo(x - 13, 22);
    g.quadraticCurveTo(x, 14, x + 13, 22);
    g.quadraticCurveTo(x + 12, 34, x, 37);
    g.quadraticCurveTo(x - 12, 34, x - 13, 22);
  });
  dot(g, rgba(0xffffff, 0.55), x - 4, 21, 4.5, 2.5, -0.3);
}

function eye(g, p, side) {
  const shape = side < 0 ? p.eyeL : p.eyeR, open = side < 0 ? p.openL : p.openR;
  const x = p.across(side * 42), y = -6, r = 15 * p.eyeSize * (shape === "wide" ? 1.12 : 1);
  const curve = (width, from, bend) =>
    line(g, width, onFur(p, INK), () => { g.moveTo(x - r, y + from); g.quadraticCurveTo(x, y + bend, x + r, y + from); });
  switch (shape) {
    case "happy": return curve(6.5, 4, -r * 1.15);
    case "closed": return curve(5, 0, r * 0.8);
    case "squint": return line(g, 6, onFur(p, INK), () => {
      g.moveTo(x + side * r * 0.8, y - r * 0.7); g.lineTo(x - side * r * 0.7, y); g.lineTo(x + side * r * 0.8, y + r * 0.7);
    });
    case "x": return line(g, 6, onFur(p, INK), () => {
      for (const d of [-r * 0.7, r * 0.7]) { g.moveTo(x - d, y - r * 0.7); g.lineTo(x + d, y + r * 0.7); }
    });
    case "heart":
      fill(g, 0xff3f7f, () => heart(g, x, y, r * 1.05 * (1 + 0.08 * sin(p.time * TAU * 1.6))));
      return dot(g, rgba(0xffffff, 0.7), x - r * 0.45, y - r * 0.45, r * 0.22, r * 0.15, -0.6);
    case "open": case "wide": break;
    default:
      g.translate(x, -7);
      g.scale(0.875 * p.eyeSize, 0.875 * p.eyeSize);
      return OLD_EYES[shape]?.(g, p, side);
  }
  if (open < 0.12) return curve(6.5, 0, 5);
  if (p.lid > 0.01) {
    // The upper lid cuts the eye along a line that slants with the mood.
    const at = new DOMMatrix().translate(x, y).rotate(-side * p.lidAng), cut = new Path2D(), lid = new Path2D();
    cut.rect(-60, -r * 1.2 + 2.4 * r * p.lid, 120, 80);
    lid.addPath(cut, at);
    g.clip(lid);
  }
  // A light rim, so that dark eyes show on dark fur.
  if (onFur(p, 0)) dot(g, p.colors.brow, x, y, r + 4, r * 1.12 * clamp(open) + 4);
  const ry = r * 1.12 * clamp(open), gx = p.gx / 6 * 5, gy = p.gy / 6 * 5;
  g.beginPath(); oval(g, x, y, r, ry); g.clip();
  const depth = [x + gx, y + gy + ry * 0.2];
  dot(g, radial(g, [...depth, 1], [...depth, r * 1.25], [0, tone(p, "iris", 0x6b3b22)], [0.45, tone(p, "iris", 0x2a160d, -0.6)], [1, 0x120806]), x, y, r, ry);
  dot(g, rgba(0xffbe8c, 0.22), x + gx, y + gy + ry * 0.45, r * 0.6, ry * 0.35);
  if (open <= 0.35 || p.sparkle <= 0) return;
  const k = min(1.3, p.sparkle * 0.8);
  dot(g, 0xffffff, x - r * 0.35 + gx, y - ry * 0.4 + gy, r * 0.32 * k, r * 0.28 * k, -0.5);
  dot(g, 0xffffff, x + r * 0.38 + gx, y + ry * 0.32 + gy, r * 0.13, r * 0.13);
  if (p.sparkle > 1.4) dot(g, 0xffffff, x + r * 0.1 + gx, y - ry * 0.65 + gy, r * 0.08, r * 0.08);
}

/** Eyes around (0, 0). */
const OLD_EYES = {
  sad(g, p, side) {
    line(g, 6, OUTLINE, () => { g.moveTo(-14, -2); g.quadraticCurveTo(0, 8, 14, -2); });
    line(g, 4, OUTLINE, () => { g.moveTo(-side * 10, -10); g.lineTo(side * 6, -14); });
  },
  star(g, p, side) {
    const shape = () => star(g, 0, 0, 22 * (1 + 0.1 * sin(p.time * TAU * 2)), 0.45, 5, p.time * 1.5 * side);
    fill(g, 0xffd166, shape); line(g, 2.5, 0xe09a20, shape);
  },
  spiral(g, p, side) {
    line(g, 4, OUTLINE, () => {
      for (let i = 0; i <= 60; i++) {
        const a = p.time * 6 * side + i * 0.32, r = 1 + i * 0.27;
        g.lineTo(cos(a) * r, sin(a) * r);
      }
    });
  },
  wink(g, p, side) {
    line(g, 6.5, OUTLINE, () => { g.moveTo(-14, 0); g.quadraticCurveTo(0, -12, 14, 0); });
    line(g, 4, OUTLINE, () => { g.moveTo(side * 13, 0); g.lineTo(side * 19, -5); });
  },
};

function brow(g, p, side) {
  if (p.browOp <= 0.01) return;
  g.globalAlpha = min(1, p.browOp);
  g.translate(p.across(side * 42), -34 * p.eyeSize + p.browY + (side < 0 ? p.browLY : p.browRY));
  g.rotate(side * p.browAng * PI / 180);
  line(g, 5.5, tone(p, "brow", 0x5e3a22), () => { g.moveTo(-11, 2); g.quadraticCurveTo(0, -4, 11, 1); });
}

function mouth(g, p) {
  const x = p.across(0) * 0.8 + p.mx * 0.9, y = 48, w = 17 * p.wide, smile = p.mc, ink = 0x3a2014;
  const cat = (wide, rise, dip) => line(g, 4, ink, () => {
    g.moveTo(x - wide, y - rise);
    g.quadraticCurveTo(x - wide / 2, y + dip, x, y);
    g.quadraticCurveTo(x + wide / 2, y + dip, x + wide, y - rise);
  });
  if (p.mouth === "w") return cat(14, 2, 6 + 3 * smile);
  if (p.mouth === "wavy") {
    return line(g, 4, ink, () => {
      for (let i = 0; i <= 24; i++) g.lineTo(x - w + i / 12 * w, y + 2 + sin(i / 6 * PI + p.time * 10) * 3);
    });
  }
  if (p.mo < 0.06) {
    if (smile > 0.2 && p.wide > 0.8) return cat(w, 3 + smile * 2, 6 * smile);
    return line(g, 4, ink, () => {
      g.moveTo(x - w * 0.8, y + 3 - 3 * smile);
      g.quadraticCurveTo(x, y + 3 + 6 * smile, x + w * 0.8, y + 3 - 3 * smile);
    });
  }
  const top = y - 2 - 2 * smile, deep = 6 + 26 * min(1.2, p.mo);
  const lips = () => {
    g.moveTo(x - w, top);
    g.quadraticCurveTo(x, y + 2, x + w, top);
    g.quadraticCurveTo(x + w * 0.9, y + deep, x, y + deep);
    g.quadraticCurveTo(x - w * 0.9, y + deep, x - w, top);
  };
  fill(g, 0x7a2e2a, lips);
  if (p.mo <= 0.2 && p.tongue <= 0.01) return;
  scoped(g, () => { g.beginPath(); lips(); g.clip(); dot(g, 0xff8a9a, x, y + deep + 2, w * 0.7, deep * 0.45); });
}

/** Over the mouth, large enough to read on the small bear too. */
function zip(g, p) {
  g.translate(p.across(0) * 0.8 + p.mx * 0.9, 51);
  const seam = () => { g.moveTo(-48, -5); g.quadraticCurveTo(0, 9, 48, -5); };
  line(g, 27, OUTLINE, seam);
  line(g, 19, 0xb9b6c4, seam);
  // Teeth that take turns from above and below.
  for (let i = 0; i <= 10; i++) {
    const u = i / 10, x = -48 + 96 * u, y = -5 + 28 * u * (1 - u);
    line(g, 5.5, OUTLINE, () => { g.moveTo(x, y + (i % 2 ? -6 : 0)); g.lineTo(x, y + (i % 2 ? 0 : 6)); });
  }
  // The tab that closed it hangs at one end.
  g.translate(50, -3); g.rotate(-0.25);
  const tab = () => g.roundRect(-10, 2, 20, 34, 8);
  fill(g, 0xf4f2f8, tab); line(g, 5, OUTLINE, tab);
  dot(g, OUTLINE, 0, 25, 4, 6);
}

function paw(g, p) {
  g.translate(p.across(p.pawX), 112 - 30 * p.paw + p.pawY);
  dot(g, radial(g, [-6, -8, 2], [0, 0, 32], [0, tone(p, "main", 0xcf9a66, 0.1)], [1, tone(p, "main", 0xa06a3f, -0.2)]), 0, 0, 30, 24);
  dot(g, tone(p, "pad", 0xf2c3a8), 0, 5, 11, 8);
  for (const x of [-12, 0, 12]) dot(g, tone(p, "pad", 0xf2c3a8), x, -10, 4.5, 4.5);
}

/** Effects that move with the head. (0, 0) is its middle. */
const WORN = {
  tear(g, p) {
    const u = p.t / p.dur;
    g.globalAlpha = u < 0.85 ? 1 : (1 - u) / 0.15;
    fill(g, 0x7cc8ff, () => drop(g, -50 + p.gx, -2 + u * 70, 10, 6, 8, 2));
  },
  streams(g, p) {
    g.globalAlpha = 0.85;
    for (const side of [-1, 1]) {
      line(g, 9, 0x7cc8ff, () => {
        for (let i = 0; i <= 12; i++) g.lineTo(side * (50 + i * 2.2) + sin(i * 0.9 - p.time * 14) * 2, -4 + i * 7);
      });
    }
  },
  blushlines(g) {
    line(g, 2.5, 0xff4f8b, () => {
      for (const side of [-1, 1]) for (const i of [-9, 0, 9]) { g.moveTo(side * 78 + i + 3, 17); g.lineTo(side * 78 + i - 3, 27); }
    });
  },
  tongueout(g, p) {
    g.translate(p.mx + 6, 54);
    g.rotate(0.22 * sin(p.time * PI));
    const tongue = () => { g.moveTo(-8, 0); g.lineTo(-8, 13); g.arc(0, 13, 8, PI, 0, true); g.lineTo(8, 0); g.closePath(); };
    fill(g, 0xff8a9a, tongue); line(g, 3, OUTLINE, tongue);
    line(g, 2, 0xe0607a, () => { g.moveTo(0, 4); g.lineTo(0, 13); });
  },
  antenna(g, p) {
    const x = 9 * sin(p.time * TAU / 1.2), y = -158;
    line(g, 5, 0xd9cfc5, () => { g.moveTo(0, -104); g.quadraticCurveTo(-x * 0.4, -134, x, y); });
    dot(g, 0x8f5d37, 0, -104, 13, 6);
    for (const phase of [0, 0.5]) {
      const u = loop(p.time, 1 / 1.2, phase);
      for (const a of [0, PI]) line(g, 3.5, rgba(0xffd166, sin(u * PI) * 0.9), () => g.arc(x, y, 16 + u * 22, a - 0.3 * PI, a + 0.3 * PI));
    }
    dot(g, 0xffd166, x, y, 8, 8);
    dot(g, 0xffffff, x - 2.5, y - 2.5, 2.5, 2.5);
  },
  headwrap(g) {
    g.beginPath(); oval(g, 0, 0, 127, 113); g.clip();
    const band = (top, bend) => () => {
      g.moveTo(-140, top); g.quadraticCurveTo(0, bend, 140, top);
      g.lineTo(140, top + 26); g.quadraticCurveTo(0, bend + 27, -140, top + 26);
    };
    fill(g, 0xf5ede0, band(-62, -92)); fill(g, 0xfffdf8, band(-84, -112));
    line(g, 2, 0xd8cbb8, () => {
      for (let x = -105; x <= 105; x += 35) { g.moveTo(x - 9, -80 + abs(x) * 0.04); g.lineTo(x + 9, -36 + abs(x) * 0.02); }
      g.moveTo(-140, -62); g.quadraticCurveTo(0, -92, 140, -62);
      g.moveTo(-140, -34); g.quadraticCurveTo(0, -62, 140, -34);
    });
    g.translate(38, -60); g.rotate(0.2);
    const plaster = () => g.roundRect(-17, -13, 34, 26, 6);
    fill(g, 0xfff5ec, plaster); line(g, 1.5, 0xd8cbb8, plaster);
    fill(g, 0xe84855, () => { g.rect(-3, -9, 6, 18); g.rect(-9, -3, 18, 6); });
  },
  book(g, p) {
    // The right page lifts over the spine to the left once per loop.
    const page = (w, lift = 0) => () => {
      g.moveTo(0, 60); g.quadraticCurveTo(w / 2, 48 - lift, w, 52 - lift);
      g.lineTo(w, 106 - lift); g.quadraticCurveTo(w / 2, 100 - lift, 0, 110);
    };
    for (const side of [-1, 1]) {
      fill(g, 0x3f6fb5, () => { g.moveTo(0, 58); g.lineTo(side * 82, 48); g.lineTo(side * 82, 112); g.lineTo(0, 116); });
      fill(g, 0xfbf3e0, page(side * 76));
      line(g, 2.5, 0xc9b99a, () => {
        for (const [i, end] of [64, 64, 64, 48].entries()) {
          g.moveTo(side * 14, 67 + i * 10); g.quadraticCurveTo(side * 38, 62 + i * 10, side * end, 64 + i * 10);
        }
      });
    }
    line(g, 3, 0x2c4f86, () => { g.moveTo(0, 60); g.lineTo(0, 112); });
    const u = (p.t - 3.1) / 0.6;
    if (u > 0 && u < 1) {
      const turning = page(74 * cos(PI * u), 10 * sin(PI * u));
      fill(g, 0xfbf3e0, turning); line(g, 2, 0xc9b99a, turning);
    }
    for (const side of [-1, 1]) dot(g, 0x8f5d37, side * 78, 98, 15, 13);
  },
  popsicle(g, p) {
    const push = 5 * max(0, sin(p.time * TAU / 2.4)) ** 2, melt = loop(p.time, 0.8);
    g.translate(6 - push * 0.5, 46 - push * 0.9); g.rotate(-0.85); g.scale(1.25, 1.25);
    const stick = () => g.rect(-4.5, 52, 9, 28);
    fill(g, 0xe9c99b, stick); line(g, 2.5, OUTLINE, stick);
    const ice = () => { g.moveTo(-15, 56); g.lineTo(-15, 15); g.arc(0, 15, 15, PI, 0); g.lineTo(15, 56); g.closePath(); };
    fill(g, 0xff6f91, ice); fill(g, 0xffc15e, () => g.rect(-15, 36, 30, 20)); line(g, 3, OUTLINE, ice);
    line(g, 3, rgba(0xffffff, 0.7), () => { g.moveTo(-8, 12); g.lineTo(-8, 30); });
    dot(g, 0xf3d9b5, 11, 3, 5, 4);
    dot(g, 0xff6f91, 9, 58 + melt * 14, 3.2 * (1 - melt * 0.4), 4.2 * (1 - melt * 0.4));
  },
};

/** Effects around the head, in the coordinates of the whole picture. */
const AROUND = {
  sparkles(g, { time }) {
    for (let i = 0; i < 4; i++) {
      const u = loop(time, 0.7, i / 4), a = sin(u * PI);
      fill(g, rgba(0xffd166, a), () => star(g, 60 + i * 80 + 10 * sin(i * 3), 70 + 40 * sin(i * 2.1) - 20 * u, 7 * a, 0.38, 4));
    }
  },
  hearts(g, { time }) {
    for (const [i, x] of [52, 308, 272].entries()) {
      const u = loop(time, 0.45, i / 3);
      fill(g, rgba(0xff4f8b, sin(u * PI)), () => heart(g, x, 290 - u * 220, i % 2 ? 13 : 9));
    }
  },
  notes(g, { time }) {
    for (let i = 0; i < 3; i++) {
      const u = loop(time, 0.5, i / 3), pair = i % 2, color = rgba(0xff9be6, sin(u * PI));
      const x = (pair ? 270 : 60) + 20 * sin(time * 2 + i), y = 260 - u * 200;
      dot(g, color, x, y, 7, 5.5, -0.4);
      if (pair) dot(g, color, x + 18, y - 4, 7, 5.5, -0.4);
      line(g, 3, color, () => {
        g.moveTo(x + 6, y - 2);
        for (const [dx, dy] of pair ? [[6, -24], [24, -28], [24, -6]] : [[6, -26], [16, -20]]) g.lineTo(x + dx, y + dy);
      });
    }
  },
  zzz(g, { time }) {
    for (let i = 0; i < 3; i++) {
      const u = loop(time, 0.35, i / 3), z = (16 + u * 18) * 0.32, x = 262 + u * 50, y = 112 - u * 80;
      line(g, 3.5, rgba(0xb9c4ff, sin(u * PI)), () => {
        for (const [dx, dy] of [[-z, -z], [z, -z], [-z, z], [z, z]]) g.lineTo(x + dx, y + dy);
      });
    }
  },
  sweat(g, { time }) { fill(g, 0x8fd3ff, () => drop(g, 292, 88 + time * 30 % 30, 14, 6, 10, 0)); },
  question(g, { time }) {
    g.globalAlpha = sin(min(time * 6, PI / 2));
    g.translate(298, 86); g.rotate(0.2 * sin(time * 3));
    line(g, 7, 0x8fd0ff, () => { g.arc(0, -10, 11, PI * 1.05, PI * 2.35); g.quadraticCurveTo(0, 2, 0, 10); });
    dot(g, 0x8fd0ff, 0, 22, 4.5, 4.5);
  },
  dots(g, { time }) {
    for (let i = 0; i < 3; i++) {
      dot(g, rgba(0xd9c8ff, 0.35 + 0.65 * max(0, sin(time * 5 - i * 0.9))), 262 + i * 20, 70 - i * 14, 5 + i * 2, 5 + i * 2);
    }
  },
  gear(g, { time }) {
    g.translate(292, 76); g.rotate(time * 1.8);
    for (let i = 0; i < 8; i++) { g.rotate(TAU / 8); fill(g, 0xcbb8ff, () => g.rect(-4, -22, 8, 10)); }
    dot(g, 0xcbb8ff, 0, 0, 15, 15); dot(g, 0x24152e, 0, 0, 6, 6);
  },
  clock(g, p) {
    g.globalAlpha = p.paw;
    g.translate(262, 282);
    dot(g, 0xfff3e0, 0, 0, 24, 24); line(g, 4, 0x8f5d37, () => oval(g, 0, 0, 24, 24));
    for (const [length, a] of [[9, p.time * 2 - 1.6], [15, p.time * 9]]) {
      line(g, 3.5, 0x3a2014, () => { g.moveTo(0, 0); g.lineTo(length * cos(a), length * sin(a)); });
    }
  },
  bulb(g, p) {
    g.globalAlpha = clamp(p.glow * 1.5);
    g.translate(70, 70);
    dot(g, radial(g, [0, 0, 2], [0, 0, 60], [0, 0xffe178, 0.55], [1, 0xffe178, 0]), 0, 0, 60, 60);
    dot(g, 0xffe27a, 0, 0, 18, 18); fill(g, 0xc9b99a, () => g.rect(-8, 16, 16, 10));
  },
  wave(g) {
    for (let i = 0; i < 3; i++) line(g, 4, rgba(0x8fd0ff, 0.75 * (1 - i / 3)), () => g.arc(300, 150, 14 + i * 12, -0.6, 0.6));
  },
  orbit(g, { time }) {
    for (let i = 0; i < 3; i++) {
      const a = time * 2.4 + i * TAU / 3;
      fill(g, 0xffd166, () => star(g, 180 + 70 * cos(a), 80 + 16 * sin(a), 8, 0.38, 4));
    }
  },
  vein(g, { time }) {
    const s = 1 + 0.18 * max(0, sin(time * TAU * 2.2));
    g.translate(262.8, 88.96); g.scale(0.92 * s, 0.92 * s);
    for (let i = 0; i < 4; i++) {
      const a = i * PI / 2 + PI / 4, x = cos(a) * 9, y = sin(a) * 9;
      line(g, 5 / s, 0xff4d4d, () => {
        g.moveTo(x + cos(a - 1.2) * 9, y + sin(a - 1.2) * 9);
        g.quadraticCurveTo(x * 0.4, y * 0.4, x + cos(a + 1.2) * 9, y + sin(a + 1.2) * 9);
      });
    }
  },
  exclaim(g, { t }) {
    const u = min(1, t / 0.25) - 1, s = 0.92 * (u * u * (2.70158 * u + 1.70158) + 1);
    if (s <= 0) return;
    g.translate(301.44, 54); g.scale(s, s); g.rotate(0.2);
    line(g, 9, 0xffd166, () => { g.moveTo(0, -24); g.lineTo(0, 6); });
    dot(g, 0xffd166, 0, 20, 5, 5);
  },
};

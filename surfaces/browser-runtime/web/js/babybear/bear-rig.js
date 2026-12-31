// BearKit/Rig.swift: channel values to node matrices. Matrices are column-major arrays
// of 16, quaternions are [x, y, z, w].
const { PI, sin, cos, asin, atan2, abs, max, min, floor, pow, sqrt, hypot } = Math;
const DEG = PI / 180;
const NAMES = ["world", "body", "head", "earR", "earL", "arm1R", "arm2R", "arm1L", "arm2L", "footR", "footL", "muzzle", "tongue",
  ...["R", "L"].flatMap(x => ["eye", "ball", "lidU", "lidD", "lashU", "lashD", "glint", "brow", "cheek", "arch", "arcb"].map(n => n + x)), "sway0", "sway1"];
const IX = Object.fromEntries(NAMES.map((n, i) => [n, i]));

export const add = (...v) => v.reduce((a, b) => [a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
export const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
export const mul = (a, s) => [a[0] * s, a[1] * s, a[2] * s];
const had = (a, b) => [a[0] * b[0], a[1] * b[1], a[2] * b[2]];
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
export const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const len = a => hypot(a[0], a[1], a[2]);
export const unit = a => mul(a, 1 / len(a));
const clamp = (x, a, b) => min(b, max(a, x));
const sstep = (a, b, x) => { const t = clamp((x - a) / (b - a), 0, 1); return t * t * (3 - 2 * t); };

export const ID = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
export const mm = (...ms) => ms.reduce((a, b) => {
  const m = new Array(16);
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) m[c * 4 + r] = a[r] * b[c * 4] + a[r + 4] * b[c * 4 + 1] + a[r + 8] * b[c * 4 + 2] + a[r + 12] * b[c * 4 + 3];
  return m;
});
const T = v => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, v[0], v[1], v[2], 1];
const S = v => [v[0], 0, 0, 0, 0, v[1], 0, 0, 0, 0, v[2], 0, 0, 0, 0, 1];
const point = (m, p) => [0, 1, 2].map(r => m[r] * p[0] + m[r + 4] * p[1] + m[r + 8] * p[2] + m[r + 12]);
const qm = (...qs) => qs.reduce(([ax, ay, az, aw], [bx, by, bz, bw]) => [
  aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx,
  aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz]);
const rx = a => [sin(a / 2), 0, 0, cos(a / 2)], ry = a => [0, sin(a / 2), 0, cos(a / 2)], rz = a => [0, 0, sin(a / 2), cos(a / 2)];
const euler = v => qm(rz(v[2]), ry(v[1]), rx(v[0])); // Blender's XYZ order
const R = ([x, y, z, w]) => [
  1 - 2 * (y * y + z * z), 2 * (x * y + z * w), 2 * (x * z - y * w), 0,
  2 * (x * y - z * w), 1 - 2 * (x * x + z * z), 2 * (y * z + x * w), 0,
  2 * (x * z + y * w), 2 * (y * z - x * w), 1 - 2 * (x * x + y * y), 0, 0, 0, 0, 1];
const turn = (m, v) => [0, 1, 2].map(r => m[r] * v[0] + m[r + 4] * v[1] + m[r + 8] * v[2]);
const unturn = (m, v) => [0, 4, 8].map(c => m[c] * v[0] + m[c + 1] * v[1] + m[c + 2] * v[2]);
/** Quaternion of the rotation whose columns are X, Y, Z. */
function fromColumns([a, b, c], [d, e, f], [g, h, i]) {
  const t = a + e + i;
  if (t > 0) { const s = 2 * sqrt(t + 1); return [(f - h) / s, (g - c) / s, (b - d) / s, s / 4]; }
  if (a > e && a > i) { const s = 2 * sqrt(1 + a - e - i); return [s / 4, (d + b) / s, (g + c) / s, (f - h) / s]; }
  if (e > i) { const s = 2 * sqrt(1 + e - a - i); return [(d + b) / s, s / 4, (h + f) / s, (g - c) / s]; }
  const s = 2 * sqrt(1 + i - a - e); return [(g + c) / s, (h + f) / s, s / 4, (b - d) / s];
}

/** The eye's place and normal on the face for a gaze, from the table in the bear file. */
function front(b, side, gx, gy) {
  const g = b.eye.grid, n = g.length, tab = b.eye.front[side];
  const f = v => { const u = clamp((v - g[0]) / (g[1] - g[0]), 0, n - 1.0001); return [Math.trunc(u), u - floor(u)]; };
  const [i, a] = f(gx), [j, d] = f(gy);
  const mix = o => [0, 1, 2].map(k => (tab[j * n + i][o + k] * (1 - a) + tab[j * n + i + 1][o + k] * a) * (1 - d) +
    (tab[(j + 1) * n + i][o + k] * (1 - a) + tab[(j + 1) * n + i + 1][o + k] * a) * d);
  return [mix(0), unit(mix(3))];
}

/** Pushes paw centres out of the head, muzzle, tummy and each other. */
function clear(b, t, hp, HR, bp, BR) {
  const r = b.rig, pr = r.arm.paw, f = r.fur * 0.5, hc = sub(r.hc, r.neck);
  const out = (P, c, rad, p, a) => {
    const q = sub(P, c), s = q.map((v, k) => abs(v / (rad[k] * a + pr * 0.8 + f))), d = pow(pow(s[0], p) + pow(s[1], p) + pow(s[2], p), 1 / p);
    return d < 1 ? add(c, mul(q, 1 / max(d, 1e-6))) : P;
  };
  for (let i = 0; i < 2; i++) {
    let p = sub(unturn(HR, sub(t[i], hp)), hc);
    p = out(p, [0, 0, 0], r.headR, r.headP, 0.97); p = out(p, r.muzzleC, r.muzzleR, 2, 0.95);
    p = unturn(BR, sub(add(turn(HR, add(p, hc)), hp), bp)); p = out(p, [0, 0, r.bz], r.bodyR, 2.2, 0.86); t[i] = add(turn(BR, p), bp);
  }
  const d = sub(t[0], t[1]), n = len(d), w = 1.72 * pr;
  if (n < w) { const k = mul(d, (w - n) / 2 / max(n, 1e-6)); t[0] = add(t[0], k); t[1] = sub(t[1], k); }
}

/** One prop's nodes, following the channels and its own clock `tau`. */
function place(b, lib, [name, vis, tau], g, body, frame, top, P) {
  const nodes = lib.f.props[name]?.nodes; if (!nodes) return;
  const made = [];
  for (const n of nodes) {
    const pt = b.points[n.pt]; if (!pt) return;
    const [space, at] = pt, root = n.up == null;
    let p = [n.at[0] + (n.centre == null ? at[0] : 0), n.at[1] + at[1], n.at[2] + at[2]], rot = n.rot ?? [0, 0, 0];
    let s = n.scl ?? 1, sx = 1, tt = tau;
    const extra = { x: 0, y: 0, z: 0, rx: 0, ry: 0, rz: 0, s: 0 }, bump = (k, v) => { extra[k in extra ? k : "s"] += v; };
    if (n.tick != null) { const u = tau * 1.5, f = min(1, (u - floor(u)) * 2.2); tt = (floor(u) + f * f * (3 - 2 * f)) / 1.5; }
    for (const [to, a, hz, ph] of n.osc ?? []) bump(to, a * sin(2 * PI * hz * tau + ph));
    for (const [to, channel, gain] of n.chan ?? []) bump(to, g(channel) * (typeof gain === "number" ? gain : b.eye.x));
    if (n.spin) rot = add(rot, mul(n.spin, 360 * tt));
    if (n.orbit) {
      const o = n.orbit, w = -2 * PI * (o[2] * tau + o[3]), f = o.length > 5 ? o[5] : 0;
      p = add(p, [o[0] * cos(w), -o[1] * sin(w) * (f === 0 ? 1 : 0.3), f === 0 ? -o[4] * sin(w) : f * sin(w)]);
    }
    if (n.flow) {
      const f = n.flow;
      let u = tau / f.per + f.ph; u -= floor(u);
      p = add(p, mul(f.to, f.arc == null ? u : 1 - (1 - u) * (1 - u))); p[0] += f.sway[0] * sin(2 * PI * f.sway[1] * u);
      if (f.arc != null) p[2] += f.arc * 4 * u * (1 - u) - 1.6 * max(0, u - 0.5);
      s *= (f.grow[0] + (f.grow[1] - f.grow[0]) * u) * min(1, u * 7) * min(1, (1 - u) * 5);
    }
    if (n.keys) {
      const k = n.keys;
      let u = (tau + (k.ph ?? 0)) % k.per, v = 0; if (u < 0) u += k.per;
      for (let i = 1; i < k.s.length; i++) { const a = k.s[i - 1], z = k.s[i]; if (a[0] <= u && u <= z[0]) v = a[1] + (z[1] - a[1]) * (u - a[0]) / max(z[0] - a[0], 1e-6); }
      if (k.axis === "x") sx = max(v, 0.001); else s *= v;
    }
    if (root) s *= vis;
    if (n.pop != null) { const x = clamp((tau - n.pop) / 0.32, 0, 1) - 1; s *= 1 + 3.2 * x * x * x + 2.2 * x * x; }
    s = max(1e-4, s * (1 + extra.s));
    let S3 = [s * sx * (n.len ?? 1), s, s];
    if (n.pt === "headc") S3 = [s * (b.rig.headR[0] + 0.1), s, s * (b.rig.headR[2] + 0.14)];
    if (sx <= 0.0011) S3 = [1e-4, 1e-4, 1e-4];
    const parent = n.up != null ? made[n.up] : space === "head" ? frame : space === "body" ? body : space === "top" ? T(top) :
      space === "pawR" ? mm(P.nodes[IX.arm2R], T(add(P.arms[0].elbowRest, [b.rig.arm.len / 2, 0, 0]))) : ID;
    const m = mm(parent, T(add(p, [extra.x, extra.y, extra.z])), R(euler(mul(add(rot, [extra.rx, extra.ry, extra.rz]), DEG))), S(S3));
    made.push(m);
    if (min(S3[0], S3[1]) > 2e-3 && hypot(m[4], m[5], m[6]) > 2e-3) P.props.push({ mesh: n.mesh, m });
  }
}

/** `b` is the bear's header, `lib` behaviors(), `player` a BearPlayer. */
export function pose(b, lib, player) {
  const g = n => player.out[lib.index[n]] ?? 0; // channels nobody uses yet read as zero
  const q = (y, p, t) => qm(rz(y * DEG), rx(p * DEG), ry(t * DEG));
  const P = { nodes: NAMES.map(() => ID), arms: [], morph: [], balls: [], props: [], lift: 0, shiftX: 0 }, r = b.rig;
  const set = (n, m) => { P.nodes[IX[n]] = m; };
  // Body and head: squash keeps volume.
  const root = [g("b_x"), 0, max(g("b_z"), -0.02)]; P.lift = max(0, root[2]); P.shiftX = root[0];
  const sq = g("b_sq"), w = 1 / sqrt(max(sq, 0.3)), Wb = q(g("b_yaw"), g("b_pitch"), g("b_tilt")), body = mm(T(root), R(Wb), S([w, w, sq]));
  const neck = r.neck, hc = r.hc, hs = g("h_sq"), hw = 1 / sqrt(max(hs, 0.3)), Wh = qm(Wb, q(g("h_yaw"), g("h_pitch"), g("h_tilt")));
  const hp = point(body, add(neck, [0, -g("h_fwd"), 0]));
  const head = mm(T(hp), R(Wh), S([hw, hw, hs]), T(mul(neck, -1))), frame = mm(head, T(hc));
  set("body", body); set("head", head);
  for (const [i, x] of ["R", "L"].entries()) {
    const sg = i ? -1 : 1, e = g("e" + x), base = i ? r.earL : r.earR, st = 1 + e * 0.004, k = 1 / sqrt(st);
    set("ear" + x, mm(T(point(head, base)), R(qm(Wh, q(-sg * e * 0.25, -e * 0.35, -sg * e * r.swing))), S([k, k, st]), T(mul(base, -1))));
    const f = g("f" + x), fp = had(r.foot, [sg, 1, 1]);
    set("foot" + x, mm(T(add(root, fp)), R(q(0, -f, sg * f * 0.4)), T(mul(fp, -1))));
  }
  // Paws: place the targets, keep them out of the fur, then bend each arm to reach.
  const HR = R(Wh), BR = R(Wb), top = add(hp, [0, 0, r.top - neck[2]]);
  const t = ["R", "L"].map((x, i) => {
    const sg = i ? -1 : 1, wt = clamp(g(`a${x}w`), 0, 1);
    const p = add(root, turn(BR, [sg * g(`a${x}x`), g(`a${x}y`), g(`a${x}z`)]));
    const h = add(hp, turn(HR, sub(add([sg * g(`a${x}hx`), g(`a${x}hy`), g(`a${x}hz`)], hc), neck)));
    const v = add(p, mul(sub(h, p), wt)); v[1] -= 0.14 * sin(PI * wt); return v;
  });
  clear(b, t, hp, HR, root, BR);
  const L = r.arm.len / 2;
  for (const [i, x] of ["R", "L"].entries()) {
    const sg = i ? -1 : 1, sh = had(r.arm.sh, [sg, 1, 1]), A = point(body, sh), d = sub(t[i], A), D = len(d), st = max(1, D / (2 * L) * 1.001), l = L * st, u = mul(d, 1 / max(D, 1e-9));
    let pole = turn(BR, [sg * 0.75, 0.1, -0.75]); pole = unit(sub(pole, mul(u, dot(pole, u))));
    const co = D > 1e-4 ? clamp(D / (2 * l), -1, 1) : 0, el = add(A, mul(u, l * co), mul(pole, l * sqrt(max(0, 1 - co * co))));
    const pal = turn(BR, [sg * g(`p${x}x`), g(`p${x}y`), g(`p${x}z`)]);
    const bone = (a, e) => { // rest bones lie along x with the palm facing the viewer
      const Y = unit(sub(e, a)), z0 = sub(pal, mul(Y, dot(pal, Y))), Z = len(z0) > 1e-3 ? unit(z0) : pole, X = cross(Y, Z);
      const m = [...X, 0, ...Y, 0, ...Z, 0, 0, 0, 0, 1];
      // times the transpose of the rest basis, whose columns are (0,0,-sg), (sg,0,0), (0,-1,0)
      return fromColumns(turn(m, [0, sg, 0]), turn(m, [0, 0, -1]), turn(m, [-sg, 0, 0]));
    };
    const er = add(sh, [sg * L, 0, 0]), upper = bone(A, el);
    let lower = bone(el, t[i]);
    if (upper.reduce((n, v, k) => n + v * lower[k], 0) < 0) lower = lower.map(v => -v);
    P.arms[i] = { elbowRest: er, elbow: el, stretch: st, upper, lower };
    const k = 1 / sqrt(st), arm = a => mm(T(el), R(a), S([st, k, k]), T(mul(er, -1)));
    set("arm1" + x, arm(upper)); set("arm2" + x, arm(lower));
  }
  // Eyes, lids, brows.
  const e = b.eye;
  for (const [i, x] of ["R", "L"].entries()) {
    const sg = i ? -1 : 1, bl0 = clamp(max(g("blink"), g("blink" + x)), 0, 1), hp0 = clamp(g("hap") + g("hap" + x), 0, 1.05), lid0 = clamp(g("lid") + g("lid" + x), 0, 1);
    const shut = clamp(max(g("blink"), g("hap") + g("hap" + x), g("lid") + g("lid" + x) - 0.3), 0, 1), mag = max(0, g("xmag" + x)), gx = g("gx"), gy = g("gy");
    const [p, n] = front(b, i, gx - sg * 0.9 * g("xeye"), gy), wide = g("wide"), mg = 1 + mag, fl = 1 - e.flat * shut;
    let loc = add(p, mul(n, -e.r[1] * e.sink), mul(n, e.out + 0.035 * shut));
    const sc = [e.r[0] * (1 + (wide - 1) * 0.6) * mg, e.r[1] * fl * (1 + (mg - 1) * 0.4), e.r[2] * wide * mg];
    const bl = bl0 * (1 - hp0), lid = max(bl, lid0 * (1 - hp0)), c = sstep(0.7, 0.93, max(bl, hp0));
    loc = sub(loc, mul(front(b, i, 0, 0)[1], c * (e.r[1] * 0.5 + 0.09 + e.out))); sc[1] *= 1 - 0.8 * c;
    const eye = mm(frame, T(loc), R(euler([asin(clamp(n[2], -1, 1)) * -0.75, 0, atan2(n[0], -n[1]) * 0.75])), S(sc));
    set("eye" + x, eye); set("ball" + x, mm(eye, R(euler([-gy * e.roll, 0, gx * e.roll]))));
    const up = mm(eye, R(rx((-84 + 114 * lid + 48 * hp0) * DEG))), dn = mm(eye, R(rx(-(-84 + 54 * max(bl, lid * 0.35) + 118 * hp0) * DEG)));
    const cl = 0.86 + 0.14 * clamp(max(bl, hp0, lid * 1.5) * 2.2, 0, 1), vis = max(0.001, 1 - 1.4 * max(bl, hp0, lid > 0.5 ? (lid - 0.5) * 2 : 0));
    set("lidU" + x, up); set("lidD" + x, dn); set("lashU" + x, mm(up, S([cl, cl, cl]))); set("lashD" + x, mm(dn, S([cl, cl, cl]))); set("glint" + x, mm(eye, S([vis, vis, vis])));
    for (const [nm, on] of [["h", hp0 >= bl], ["b", hp0 < bl]]) {
      const a = max(0.001, on ? c : 0);
      set(`arc${nm}${x}`, mm(frame, T(b.arcs[nm + x]), S([a > 0.01 ? 0.5 + 0.5 * a : 0.001, a, a])));
    }
    const tab = b.brow.front[i], bz = clamp((g(`br${x}z`) - b.brow.z0) / (b.brow.z1 - b.brow.z0), 0, 0.9999) * (tab.length - 1), j = Math.trunc(bz), f = bz - j;
    const mix = o => [0, 1, 2].map(k => tab[j][o + k] * (1 - f) + tab[j + 1][o + k] * f), bn = unit(mix(3));
    set("brow" + x, mm(frame, T(add(mix(0), mul(bn, b.brow.h * 0.25 + b.brow.out))),
      R(euler([asin(clamp(bn[2], -1, 1)) * -0.8, sg * (b.brow.ang - g(`br${x}a`)) * DEG, atan2(bn[0], -bn[1]) * 0.8]))));
  }
  // Mouth. The browser's no-voice signal closes it independently of mood.
  const zipped = player.zip === true;
  P.zip = zipped ? [-0.32, 0.32].map(x => point(frame, add(r.muzzleC, [x * r.muzzleR[0], -r.muzzleR[1] - 0.035, b.mouth.tz - 0.1 * r.muzzleR[2]]))) : undefined;
  let op = 0;
  b.morph.keys.forEach((m, i) => { const v = zipped ? (m === "flat" ? 1 : 0) : clamp(g("m_" + m), -0.05, 1.1); P.morph[i] = v; op += v * ({ open: 1, wide: 0.55, grin: 1, O: 0.55, oo: 0.1 }[m] ?? 0); });
  op = clamp(op, 0, 1);
  const ch = g("ch"), mc = r.muzzleC, mr = r.muzzleR, blep = zipped ? 0 : g("blep");
  const muz = mm(frame, T(mc), S([1 + 0.05 * ch - 0.03 * op, 1, (1 + 0.08 * op - 0.05 * g("m_oo")) * 0.99 + 0.01]));
  set("muzzle", mm(muz, T(mul(add(hc, mc), -1))));
  const tz = b.mouth.tz - (0.1 + 0.2 * op) * mr[2], ts = max(0.2, op, blep);
  const tl = add([0, -sqrt(max(0.05, 1 - pow(tz / mr[2], 2))) * mr[1] + b.mouth.depth * 0.75 + 0.02, tz], mul([0, -0.17, -0.075], blep));
  set("tongue", mm(muz, T(tl), S([ts, ts, ts])));
  for (const [i, k] of b.cheeks.slice(0, 2).entries()) {
    const s = 1 + 0.18 * (ch - 0.25);
    set("cheek" + "RL"[i], mm(frame, T(add(k.at, [0, 0, 0.05 * (ch - 0.25)], mul(k.n, 0.02 * (ch - 0.25)))), R(euler(k.rot)), S([s, s, s])));
  }
  b.sway.forEach((s, i) => {
    const rest = [s.rot[1], s.rot[2], s.rot[3], s.rot[0]], a = [0, 0, 0];
    for (const [channel, axis, gain] of s.drive) a[axis] += g(channel) * gain * DEG;
    set("sway" + i, mm(P.nodes[IX[s.parent]], T(s.pivot), R(qm(rest, euler(a), [-rest[0], -rest[1], -rest[2], rest[3]])), T(mul(s.pivot, -1))));
  });
  const fc = r.footC, pr = r.arm.paw * 1.1;
  P.balls = [[...point(frame, [0, 0, 0]), (r.headR[0] + r.headR[2]) / 2 * 0.97], [...point(body, [0, 0, r.bz]), (r.bodyR[0] + r.bodyR[2]) / 2 * 0.95],
    [...t[0], pr], [...t[1], pr], [...add(root, fc), r.footR[0] * 1.05], [...add(root, had(fc, [-1, 1, 1])), r.footR[0] * 1.05]];
  for (const prop of player.props) place(b, lib, prop, g, body, frame, top, P);
  return P;
}

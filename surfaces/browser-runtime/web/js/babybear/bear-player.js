// BearKit/Player.swift and Behaviors.swift, step for step: 240 steps a second, step
// targets, springs, layered waves. dev/bears-3d.test.mjs compares it with the Swift code.
const { PI, sin, min, max, pow, abs } = Math;
const DT = 1 / 240, SMOOTH = 0.028, FADE = 0.22;
const scaled = c => c.startsWith("b_") || c.startsWith("h_") || c.startsWith("br") || ["eL", "eR", "fL", "fR", "ch", "wide"].includes(c);

/** behaviors.json with its lookups. */
export function behaviors(file) {
  const index = Object.fromEntries(file.channels.map((c, i) => [c.name, i]));
  const byName = new Map(file.behaviors.map(b => [b.name, b]));
  // Follows aliases and a bear's own version of a behaviour. Unknown names give idle.
  const find = (name, bear) => {
    const n = file.aliases[name] ?? name;
    return byName.get(file.signatures[n]?.[String(bear)] ?? n) ?? byName.get("idle");
  };
  return { f: file, index, find };
}

function track(b, lib, points, k) {
  const c = new Map(), at = i => c.get(i) ?? c.set(i, [[], []]).get(i);
  for (const [n, v] of Object.entries(b.keys ?? {})) {
    const i = lib.index[n]; if (i === undefined) continue;
    const r = lib.f.channels[i].rest, g = scaled(n) ? k : n.startsWith("m_") || n.startsWith("hap") ? min(1, k) : 1;
    c.set(i, [v.map(p => p[0]), v.map(p => r + (p[1] - r) * g)]);
  }
  // An arm key is [time, point, offset xyz, palm xyz].
  for (const [x, keys] of Object.entries(b.arms ?? {})) for (const [t, point, dx, dy, dz, px, py, pz] of keys) {
    const p = points[point]; if (!p) continue;
    const head = p[0] === "head", a = [p[1][0] + dx, p[1][1] + dy, p[1][2] + dz], s = head ? "h" : "";
    for (const [n, w] of [[`a${x}${s}x`, a[0]], [`a${x}${s}y`, a[1]], [`a${x}${s}z`, a[2]], [`a${x}w`, head ? 1 : 0], [`p${x}x`, px], [`p${x}y`, py], [`p${x}z`, pz]]) {
      const q = at(lib.index[n]); q[0].push(t); q[1].push(w);
    }
  }
  const waves = (b.waves ?? []).flatMap(([channel, amp, hz, t0, t1, phase]) =>
    lib.index[channel] === undefined ? [] : [{ i: lib.index[channel], amp, hz, t0, t1, phase }]);
  return { b, gain: k, keys: [...c], waves };
}

export class BearPlayer {
  #layers = []; #base; #over; #seq; #seqt = 0; #vis = new Map(); #talk = 0; #look = [0, 0]; #carry = 0; #cache = new Map();
  level = null; gaze = null; T = 0; baseName = "idle";
  /** `points` and `skipProps` come from the bear's header, `num` is 1-10. */
  constructor(lib, { points, num, skipProps }, base = "idle") {
    this.lib = lib; this.points = points; this.num = num; this.skip = new Set(skipProps);
    const C = lib.f.channels, ix = lib.index, r = C.map(c => c.rest);
    for (const x of ["R", "L"]) {
      for (const [k, p] of [["", points.rest[1]], ["h", points.chin[1]]]) ["x", "y", "z"].forEach((q, i) => { r[ix[`a${x}${k}${q}`]] = p[i]; });
      ["x", "y", "z"].forEach((q, i) => { r[ix[`p${x}${q}`]] = [0, -0.2, -1][i]; });
    }
    this.rest = r; this.y = [...r]; this.s1 = [...r]; this.s2 = [...r]; this.out = [...r]; this.yd = r.map(() => 0);
    this.K = C.map(c => [c.damp / (PI * c.hz), 1 / pow(2 * PI * c.hz, 2), c.antic * c.damp / (2 * PI * c.hz)]);
    this.mouths = C.flatMap((c, i) => c.name.startsWith("m_") ? [[i, c.name.slice(2)]] : []);
    this.breath = [[ix.b_sq, 0.012, 0], [ix.h_pitch, 0.8, -1], [ix.eL, 1.5, -1.6], [ix.eR, 1.5, -1.6]];
    this.setBase(base);
  }
  #start(b, k) {
    const id = `${b.name}|${k}`;
    if (!this.#cache.has(id)) this.#cache.set(id, track(b, this.lib, this.points, k));
    const layer = { tr: this.#cache.get(id), t: 0, w: 0, on: true, once: false };
    this.#layers.push(layer); return layer;
  }
  /** The state the bear is in until told otherwise. Loops; blends from whatever it was doing. */
  setBase(name, k = 1) {
    const d = this.lib.find(name, this.num); this.baseName = d.name;
    if (this.#base) this.#base.on = false;
    this.#seq = d.steps ? { d, i: 0, k } : undefined;
    this.#base = this.#start(d.steps ? this.lib.find(d.steps[0][0], this.num) : d, k);
    this.#seqt = 0;
  }
  /** Plays a behaviour once over the base. Interrupts any other one-shot. */
  play(name, k = 1) {
    if (this.#over) this.#over.on = false;
    this.#over = this.#start(this.lib.find(name, this.num), k); this.#over.once = true;
  }
  get playing() { return this.#over?.tr.b.name; }
  /** Ends a one-shot early. */
  stop() { if (this.#over) this.#over.on = false; this.#over = undefined; }
  /** Long gaps (a sleeping window) are capped at a quarter of a second. */
  advance(seconds) {
    this.#carry += max(0, min(seconds, 0.25));
    while (this.#carry >= DT - 1e-9) { this.#carry -= DT; this.step(); }
  }
  step() {
    const dt = DT, { lib, rest, out } = this, ix = lib.index; this.T += dt;
    const seq = this.#seq;
    if (seq) {
      this.#seqt += dt;
      if (this.#seqt >= seq.d.steps[seq.i][1] - 1e-9) {
        seq.i = (seq.i + 1) % seq.d.steps.length; this.#seqt = 0;
        this.#base.on = false; this.#base = this.#start(lib.find(seq.d.steps[seq.i][0], this.num), seq.k);
      }
    }
    for (const q of this.#layers) { q.t += dt; q.w = q.on ? min(1, q.w + dt / FADE) : q.w - dt / FADE; }
    this.#layers = this.#layers.filter(q => q.w > 0);
    for (const q of this.#layers) if (!q.once && q.tr.b.loop && q.t >= q.tr.b.length - 1e-9) q.t -= q.tr.b.length;
    const o = this.#over;
    if (o && o.t >= o.tr.b.length - 1e-9) { o.on = false; this.#over = undefined; }
    const X = [...rest], add = rest.map(() => 0), want = new Map(), active = [this.#base, this.#over].filter(Boolean);
    for (const q of active) {
      for (const [i, [T, V]] of q.tr.keys) {
        let j = -1;
        while (j + 1 < T.length && T[j + 1] <= q.t + 1e-9) j++;
        if (j >= 0) X[i] = V[j]; else if (q.tr.b.loop) X[i] = V[V.length - 1];
      }
      for (const [name, from, to] of q.tr.b.props ?? []) want.set(name, want.get(name) || (from <= q.t && (to == null || q.t < to)));
    }
    for (const q of this.#layers) {
      const w = q.w * q.w * (3 - 2 * q.w);
      for (const v of q.tr.waves) {
        let e = 1;
        if (v.t0 != null && v.t1 != null) e = max(0, min(1, (q.t - v.t0) / 0.25)) * max(0, min(1, (v.t1 - q.t) / 0.25));
        e = e * e * (3 - 2 * e);
        add[v.i] += w * v.amp * q.tr.gain * e * sin(2 * PI * v.hz * (q.t - (v.t0 ?? 0)) + v.phase);
      }
      for (const s of q.tr.b.blinks ?? []) {
        const u = q.t - s;
        if (u > 0 && u < 0.3) { const v = w * (u < 0.08 ? u / 0.08 : u < 0.14 ? 1 : (0.3 - u) / 0.16); add[ix.blink] += v; add[ix.brLz] -= 0.12 * v; add[ix.brRz] -= 0.12 * v; }
      }
    }
    for (const [i, a, ph] of this.breath) add[i] += a * sin(2 * PI * lib.f.breath * this.T + ph);
    // Voice on top of whatever the face is doing.
    const sp = [this.#over, this.#base].find(q => q?.tr.b.speech === true), t = sp?.t ?? this.T, TR = lib.f.speech;
    const [mouth, amount] = TR.track[Math.trunc(t / TR.slot + 1e-6) % TR.track.length], level = this.level;
    const a = level == null ? amount : level * (0.55 + 0.45 * amount);
    this.#talk += ((level != null || sp ? 1 : 0) - this.#talk) * min(1, dt * 12);
    const talk = this.#talk;
    if (talk > 0.001) {
      for (const [i, m] of this.mouths) X[i] = X[i] * (1 - talk * (m === "grin" ? 0.65 : 1)) + talk * (m === mouth ? a : 0);
      const v = talk * (level == null ? 1 : min(1, level * 1.6)), w = 2 * PI / 7.8;
      add[ix.h_pitch] += 2.2 * v * sin(13 * w * t); add[ix.b_sq] += 0.008 * v * sin(13 * w * t + 1);
      const br = 0.22 * v * sin(5 * w * t); add[ix.brLz] += br; add[ix.brRz] += br;
    }
    const g = this.gaze ?? [0, 0], look = this.#look;
    for (let i = 0; i < 2; i++) look[i] += (g[i] - look[i]) * min(1, dt * 9);
    if (look[0] || look[1]) {
      X[ix.gx] = max(-1.2, min(1.2, X[ix.gx] + look[0])); X[ix.gy] = max(-1.2, min(1.2, X[ix.gy] + look[1]));
      X[ix.h_yaw] += 7 * look[0]; X[ix.h_pitch] -= 5 * look[1];
    }
    const k = min(1, dt / SMOOTH), { s1, s2, y, yd, K } = this;
    for (let i = 0; i < X.length; i++) {
      s1[i] += (X[i] - s1[i]) * k;
      const was = s2[i]; s2[i] += (s1[i] - was) * k;
      const xd = (s2[i] - was) / dt;
      y[i] += dt * yd[i]; yd[i] += dt * (s2[i] + K[i][2] * xd - y[i] - K[i][0] * yd[i]) / K[i][1];
      out[i] = y[i] + add[i];
    }
    for (const name of new Set([...want.keys(), ...this.#vis.keys()])) {
      const v = this.#vis.get(name) ?? [0, 0, 0], on = want.get(name) === true, f = on ? 3 : 4.5, z = on ? 0.5 : 1;
      v[0] += dt * v[1]; v[1] += dt * ((on ? 1 : 0) - v[0] - z / (PI * f) * v[1]) * pow(2 * PI * f, 2);
      v[2] = on || v[0] > 0.02 ? v[2] + dt : 0;
      if (!on && abs(v[0]) < 1e-5 && abs(v[1]) < 1e-5) this.#vis.delete(name); else this.#vis.set(name, v);
    }
  }
  /** Visible props: [name, size 0...1, seconds since it appeared]. */
  get props() {
    return [...this.#vis].filter(([n, v]) => v[0] > 0.004 && !this.skip.has(n)).map(([n, v]) => [n, max(0, v[0]), v[2]]);
  }
  value(channel) { return this.out[this.lib.index[channel]]; }
}

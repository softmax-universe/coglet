// Which pose Babybear is in at a given moment. A port of the Mac app's
// BearFace.swift, BearTimeline.swift and BearFacePlayer.swift, playing the same
// expressions.json (build.sh turns it into expressions.js).
const DEFAULTS = {
  hx: 0, hy: 0, rot: 0, sx: 1, sy: 1, earL: 0, earR: 0, eyeL: "open", eyeR: "open",
  openL: 1, openR: 1, eyeSize: 1, gx: 0, gy: 0, sparkle: 1,
  lid: 0, lidAng: 0, browOp: 0, browY: 0, browAng: 0, browLY: 0, browRY: 0,
  mouth: "shape", mx: 0, mw: 24, mo: 0, mc: 0.6, tongue: 0, talk: 0,
  blush: 0.35, blink: 1, breathe: 1, life: 1,
  sq: 0, yaw: 0, earDrop: 0, glow: 0, paw: 0, pawX: 62, pawY: 0,
};
const NUMERIC = Object.keys(DEFAULTS).filter((key) => typeof DEFAULTS[key] === "number");
const BLEND_SECONDS = 0.22;
/** Reads as a face when nothing may move. */
const STILL = 0.5;
/** Seconds of idling between two things Babybear does on its own. */
const ANTIC_GAP = [15, 35];

const { sin, cos, abs, floor, max, min, PI, exp } = Math;
const hash = (n) => { const s = sin(n * 127.1 + 311.7) * 43758.5453; return s - floor(s); };
function noise(x) {
  const i = floor(x), f = x - i, u = f * f * (3 - 2 * f);
  return hash(i) * (1 - u) + hash(i + 1) * u;
}
const EASE = {
  lin: (t) => t,
  io: (t) => 0.5 - 0.5 * cos(PI * t),
  out: (t) => 1 - (1 - t) ** 2,
  in: (t) => t * t,
  back: (t) => (t - 1) ** 2 * (2.70158 * (t - 1) + 1.70158) + 1,
  step: (t) => (t < 1 ? 0 : 1),
};
const WAVE = {
  sin, cos,
  abs: (x) => abs(sin(x)),
  pos: (x) => max(0, sin(x)),
  noise: (x) => noise(x) * 2 - 1,
  level: (_, level) => level,
  one: () => 1,
};

/** The value at `t` of a track of `[time, value, ease]` rows. Names step. */
function sample(track, t) {
  if (typeof track[0][1] === "string") return (track.findLast((row) => t >= row[0]) ?? track[0])[1];
  if (t <= track[0][0]) return track[0][1];
  for (let i = 1; i < track.length; i++) {
    const [t0, v0] = track[i - 1], [t1, v1, ease = "io"] = track[i];
    if (t <= t1) return v0 + (v1 - v0) * EASE[ease](t1 === t0 ? 1 : (t - t0) / (t1 - t0));
  }
  return track.at(-1)[1];
}

/** `time` counts from the start of the expression. `clock` never restarts, so
 *  that blinking and breathing go on across expressions. */
export function poseOf({ dur = 0, pose = {}, tracks = {}, waves = {}, fx = [] }, time, clock) {
  const t = dur ? time % dur : time;
  const p = { ...DEFAULTS, ...pose, fx, t, time, dur: dur || 1 };
  for (const [key, track] of Object.entries(tracks)) p[key] = sample(track, t);
  const level = max(0, noise(time * 9) * 1.2 - 0.15) * (noise(time * 1.3 + 7) > 0.25 ? 1 : 0.1);
  for (const [key, terms] of Object.entries(waves)) {
    for (const [fn, a = 0, w = 0, phase = 0, decay = 0] of terms) {
      p[key] += a * WAVE[fn](w * time + phase, level) * exp(-decay * time);
    }
  }
  if (p.breathe) p.sy *= 1 + 0.012 * sin(clock * 2 * PI / 4);
  if (p.blink) {
    const k = floor(clock / 3.8), at = clock - k * 3.8 - hash(k) * 1.6;
    const shut = at > 0 && at < 0.16 ? sin(PI * at / 0.16) : 0;
    p.openL *= 1 - shut; p.openR *= 1 - shut;
  }
  if (p.talk) {
    p.mo = max(p.mo, min(1, level) * p.talk);
    p.mw += 6 * level * p.talk;
  }
  if (p.life) fidget(p, clock);
  return p;
}

/** The gaze jumps a little every 1.4 s, and an ear flicks about every 9 s. */
function fidget(p, clock) {
  const k = floor(clock / 1.4), step = min(1, (clock - k * 1.4) / 0.05);
  const x = (k) => (hash(k * 3.1 + 5) * 2 - 1) * 1.2, y = (k) => (hash(k * 7.7 + 1) * 2 - 1) * 0.8;
  p.gx += x(k - 1) + (x(k) - x(k - 1)) * step;
  p.gy += y(k - 1) + (y(k) - y(k - 1)) * step;
  const f = floor(clock / 9), at = clock - f * 9 - hash(f + 40) * 6;
  if (at > 0 && at < 0.35 && p.earDrop < 0.5) {
    const flick = sin(PI * at / 0.35) * 10;
    if (hash(f + 80) < 0.5) p.earL += flick; else p.earR -= flick;
  }
}

function blend(a, b, u) {
  const p = { ...b };
  for (const key of NUMERIC) p[key] = a[key] + (b[key] - a[key]) * u;
  if (u < 0.5) Object.assign(p, { eyeL: a.eyeL, eyeR: a.eyeR, mouth: a.mouth });
  const squash = 1 - 0.85 * sin(PI * u);
  p.openL *= squash; p.openR *= squash;
  return p;
}

/** Holds a state, such as `idle`, and plays beats, such as `poke`, over it. */
export class Player {
  #library; #random;
  #state = "idle";
  #now = null; // {name, expression, start}
  #before = null;
  #beatEnd = null;
  #antic = { due: null, last: null, playing: false };

  constructor(library, random = Math.random) { this.#library = library; this.#random = random; }

  get showing() { return this.#now?.name ?? this.#state; }
  get playingBeat() { return this.#beatEnd !== null; }
  // Identity changes on every expression start, including a repeated beat.
  get instance() { return this.#now; }

  /** The expression called `name`, or undefined. The name comes from a coglet. */
  #find(name) {
    const all = this.#library, own = (o) => Object.hasOwn(o, name);
    if (own(all._aliases)) name = all._aliases[name];
    return own(all) && !name.startsWith("_") ? { name, expression: { ...all[name], ...all[name].v2 } } : undefined;
  }

  #go(name, clock) {
    this.#before = this.#now && { ...this.#now, until: clock + BLEND_SECONDS };
    this.#now = { ...this.#find(name), start: clock };
  }

  #beat(name, clock) {
    this.#go(name, clock);
    this.#beatEnd = clock + (this.#library._beats[name] ?? (this.#now.expression.dur || 1));
    this.#antic.playing = false;
  }

  /** Show `name`: a beat plays once, anything else stays. Unknown names do nothing. */
  show(name, clock) {
    const found = this.#find(name);
    if (!found) return;
    const { _beats, _v2_beats } = this.#library;
    if (Object.hasOwn(_beats, name) || _v2_beats.includes(name)) return this.#beat(name, clock);
    if (this.#antic.playing) { this.#beatEnd = null; this.#antic.playing = false; }
    if (name === this.#state && this.showing === found.name) return;
    this.#state = name;
    if (this.#beatEnd === null) this.#go(name, clock);
  }

  #idle(clock) {
    const antic = this.#antic;
    if (this.#state !== "idle" || this.#beatEnd !== null) { antic.due = null; return; }
    antic.due ??= clock + ANTIC_GAP[0] + (ANTIC_GAP[1] - ANTIC_GAP[0]) * this.#random();
    if (clock < antic.due) return;
    const choices = this.#library._idle_antics.filter((name) => name !== antic.last);
    antic.last = choices[floor(this.#random() * choices.length)];
    this.#beat(antic.last, clock);
    antic.playing = true;
  }

  /** The pose now, or if `still`, one that does not move within an expression. */
  pose(clock, still = false) {
    if (this.#beatEnd !== null && clock >= this.#beatEnd) {
      this.#beatEnd = null; this.#antic.playing = false;
      this.#go(this.#state, clock);
    }
    if (!this.#now) this.#go(this.#state, clock);
    if (still) return { ...poseOf(this.#now.expression, STILL, STILL), name: this.showing };
    this.#idle(clock);
    const at = ({ name, expression, start }) => ({ ...poseOf(expression, clock - start, clock), name });
    const pose = at(this.#now), before = this.#before;
    return before && clock < before.until ? blend(at(before), pose, 1 - (before.until - clock) / BLEND_SECONDS) : pose;
  }
}

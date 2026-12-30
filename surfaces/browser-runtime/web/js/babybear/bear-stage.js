// The 3D bears behind the compact stage's interface: select(choice), show(name),
// draw(clock, still, level). WebGL draws off screen and each frame is copied to the
// given 2D canvas, so the compact bear takes over on the same canvas, with no blank
// frame, while a model loads and when WebGL2, loading or the context fails.
import { readProps, loadBear, loadLibrary } from "./bear-file.js";
import { BearRenderer } from "./bear-renderer.js";
import { BearPlayer, behaviors as bearBehaviors } from "./bear-player.js";
import { draw } from "./draw.js";
import { poseOf } from "./pose.js";
import { appearance } from "./selection.js";
import { behaviors } from "./catalog.js";

const LOOPS = ["idle", "thinking", "speaking"];
let library; // shared by every stage, fetched with the first 3D bear
function shared() {
  return library ??= loadLibrary().then(async l => ({
    lib: bearBehaviors(l.behaviors), schemes: l.schemes.schemes,
    props: await readProps(Uint8Array.from(atob(l.props), c => c.charCodeAt(0))),
  })).catch(e => { library = undefined; throw e; });
}

/** A settled pose for Reduce Motion and pictures: the behaviour a moment in. */
export function settled(lib, header, name) {
  const player = new BearPlayer(lib, header), b = lib.find(name, header.num);
  player.setBase(b.loop ? name : "idle");
  for (let i = 0; i < 480; i++) player.step();
  if (!b.loop) player.play(name);
  for (let i = 0; i < Math.trunc(Math.min(b.length * 0.45, 2.4) * 240); i++) player.step();
  return player;
}
const header = model => ({ ...model.h, num: model.h.num });

function compact(g, look, name, elapsed, clock) {
  draw(g, { ...poseOf(behaviors[name] ?? behaviors.idle, elapsed, clock), appearance: look });
}

export class Stage3D {
  #renderer; #model; #assets; #player; #wanted; #last; #still; #failed = false;
  name = "idle"; since = 0;
  /** `ready` is called when a model has arrived, for a caller that is not animating. */
  constructor(canvas, ready = () => {}) {
    this.canvas = canvas; this.ready = ready;
    this.select({ bear: 1, scheme: "original" });
  }
  get solid() { return Boolean(this.#model) && !this.#failed; }
  select(choice) {
    this.look = appearance(choice); this.#still = undefined;
    const id = this.look.id;
    if (this.#wanted === id && !this.#failed) return this.loading;
    this.#wanted = id; this.#model = this.#player = undefined; this.#failed = false;
    return this.loading = this.#load(id);
  }
  async #load(id) {
    try {
      const assets = await shared(), model = await loadBear(id);
      if (this.#wanted !== id) return;
      if (!this.#renderer || this.#renderer.lost) this.#open(assets);
      this.#renderer.use(model); this.#assets = assets; this.#model = model;
      this.ready();
    } catch (e) {
      if (this.#wanted === id) this.#fail(e);
    }
  }
  #open(assets) {
    const off = document.createElement("canvas");
    this.#renderer = new BearRenderer(off, assets.props);
    off.addEventListener("webglcontextlost", () => { if (this.#renderer?.canvas === off) this.#fail(Error("WebGL context lost")); });
  }
  #fail(error) {
    console.warn("3D bear unavailable:", error.message);
    this.#failed = true; this.#model = this.#player = undefined;
    this.#renderer?.dispose(); this.#renderer = undefined;
  }
  show(name, clock = performance.now() / 1000) {
    this.name = name; this.since = clock; this.#still = undefined;
    if (!this.#player) return;
    this.#player.stop();
    this.#player.setBase(LOOPS.includes(name) ? name : "idle");
    if (!LOOPS.includes(name)) this.#player.play(name);
  }
  /** `level` is the loudness of the voice being played, 0...1, or null. */
  draw(clock, still = false, level = null) {
    if (document.hidden) { this.#last = undefined; return; }
    let elapsed = clock - this.since;
    if (!LOOPS.includes(this.name) && elapsed >= (behaviors[this.name] ?? behaviors.idle).dur) {
      this.name = "idle"; this.since = clock; elapsed = 0;
    }
    const g = this.canvas.getContext("2d"), size = this.canvas.width;
    if (this.#model && this.#renderer && !this.#renderer.lost) {
      try {
        const { lib, schemes } = this.#assets, scheme = schemes.find(s => s.name === this.look.scheme);
        let player;
        if (still) {
          player = this.#still ??= settled(lib, header(this.#model), this.name);
          this.#player = undefined;
        } else {
          if (!this.#player) {
            this.#player = new BearPlayer(lib, header(this.#model));
            this.show(this.name, this.since); this.#last = undefined;
            this.#player.advance(0.25);
          }
          player = this.#player; player.level = level;
          player.advance(this.#last === undefined ? 0 : clock - this.#last);
        }
        this.#renderer.draw(size, lib, scheme, player);
        if (!this.#renderer.lost) {
          this.#last = clock;
          g.setTransform(1, 0, 0, 1, 0, 0); g.clearRect(0, 0, size, size); g.drawImage(this.#renderer.canvas, 0, 0);
          return;
        }
      } catch (e) { this.#fail(e); }
    }
    compact(g, this.look, this.name, still ? 0.5 : elapsed, still ? 0.5 : clock);
  }
  dispose() { this.#wanted = undefined; this.#model = this.#player = undefined; this.#renderer?.dispose(); this.#renderer = undefined; }
}

/**
 * Ten still pictures in one scheme, from one WebGL context that is freed afterwards.
 * `picture(id, canvas)` is called for each in turn; a bear that cannot be drawn in 3D
 * gets the compact one. This fetches every model, so call it only on demand.
 */
export async function pictures(scheme, size, picture) {
  let renderer, assets;
  try {
    assets = await shared();
    renderer = new BearRenderer(document.createElement("canvas"), assets.props);
  } catch { /* Compact pictures. */ }
  for (let id = 1; id <= 10; id++) {
    const canvas = document.createElement("canvas"); canvas.width = canvas.height = size;
    const g = canvas.getContext("2d");
    try {
      const model = await loadBear(id);
      renderer.use(model);
      renderer.draw(size, assets.lib, assets.schemes.find(s => s.name === scheme), settled(assets.lib, header(model), "idle"));
      if (renderer.lost) throw Error("WebGL context lost");
      g.drawImage(renderer.canvas, 0, 0);
    } catch {
      compact(g, appearance({ bear: id, scheme }), "idle", 0.5, 0.5);
    }
    picture(id, canvas);
  }
  renderer?.dispose();
}

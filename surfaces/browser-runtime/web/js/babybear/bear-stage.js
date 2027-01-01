// The 3D bears behind the compact stage's interface: select(choice), show(name),
// draw(clock, still, level). WebGL draws off screen and each frame is copied to the
// given 2D canvas, so the compact Stage takes over on the same canvas, with no blank
// frame, while a model loads and when WebGL2, loading or the context fails.
// Nothing is fetched before the first draw.
import { readProps, loadBear, loadLibrary } from "./bear-file.js";
import { BearRenderer } from "./bear-renderer.js";
import { BearPlayer, behaviors as bearBehaviors } from "./bear-player.js";
import { Stage } from "./stage.js";
import { appearance, selection } from "./selection.js";
import { behaviors } from "./catalog.js";
import { extend, wear } from "./wear.js";

const LOOPS = ["idle", "thinking", "speaking"];
let library; // shared by every stage, fetched with the first 3D bear
function shared() {
  return library ??= loadLibrary().then(async l => ({
    lib: bearBehaviors(l.behaviors), schemes: l.schemes.schemes,
    props: extend(await readProps(Uint8Array.from(atob(l.props), c => c.charCodeAt(0)))),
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

export class Stage3D {
  #compact; #renderer; #model; #assets; #player; #loading; #last; #still; #failed = false; #generation = 0;
  name = "idle"; since = 0;
  /** `ready` requests repaint after async loading or context loss, even when not animating. */
  constructor(canvas, ready = () => {}) {
    this.canvas = canvas; this.ready = ready; this.#compact = new Stage(canvas);
    this.select({ bear: 1, scheme: "original" });
  }
  get solid() { return Boolean(this.#model) && !this.#failed; }
  select(choice) {
    const id = this.look?.id;
    const chosen = selection({ outfit: this.look?.outfit ?? null, ...choice });
    this.look = { ...appearance(chosen), scheme: chosen.scheme, outfit: chosen.outfit };
    this.#compact.select(choice); this.#still = undefined;
    if (this.look.id !== id || this.#failed) { this.#generation++; this.#model = this.#player = this.#loading = undefined; this.#failed = false; }
  }
  /** Fetches the chosen bear, once. draw() does this by itself. */
  load() { return this.#loading ??= this.#load(this.look.id, this.#generation); }
  async #load(id, generation) {
    try {
      const assets = await shared();
      if (this.look?.id !== id || generation !== this.#generation) return;
      const model = await loadBear(id);
      if (this.look?.id !== id || generation !== this.#generation) return;
      if (!this.#renderer || this.#renderer.lost) this.#open(assets);
      this.#renderer.use(model); this.#assets = assets; this.#model = model;
      this.ready();
    } catch (e) {
      if (this.look?.id === id && generation === this.#generation) this.#fail(e);
    }
  }
  #open(assets) {
    const off = document.createElement("canvas");
    this.#renderer = new BearRenderer(off, assets.props);
    off.addEventListener("webglcontextlost", () => { if (this.#renderer?.canvas === off) { this.#fail(Error("WebGL context lost")); this.ready(); } });
  }
  #fail(error) {
    console.warn("3D bear unavailable:", error.message);
    this.#failed = true; this.#model = this.#player = undefined;
    this.#renderer?.dispose(); this.#renderer = undefined;
  }
  show(name, clock = performance.now() / 1000) {
    this.name = name; this.since = clock; this.#still = undefined;
    if (!this.#player) return;
    const loop = this.#assets.lib.find(name, this.#model.h.num).loop;
    this.#player.stop();
    this.#player.setBase(loop ? name : "idle");
    if (!loop) this.#player.play(name);
  }
  /** `level` is the loudness of the voice being played, 0...1, or null. */
  pause() { this.#last = undefined; }
  draw(clock, still = false, level = null, signals = {}) {
    if (document.hidden) { this.#last = undefined; return; }
    this.load();
    if (!signals.held && !LOOPS.includes(this.name) && clock - this.since >= (behaviors[this.name] ?? behaviors.idle).dur) {
      this.name = "idle"; this.since = clock; this.#still = undefined;
    }
    if (this.#model && this.#renderer && !this.#renderer.lost) {
      try {
        const { lib, schemes } = this.#assets, scheme = schemes.find(s => s.name === this.look.scheme);
        let player;
        if (still) {
          player = this.#still ??= settled(lib, this.#model.h, this.name);
          this.#player = undefined;
        } else {
          if (!this.#player) {
            this.#player = new BearPlayer(lib, this.#model.h);
            this.show(this.name, this.since); this.#last = undefined;
            this.#player.advance(0.25);
          }
          player = this.#player; player.level = level; player.gaze = signals.gaze ?? null;
          player.advance(this.#last === undefined ? 0 : clock - this.#last);
        }
        player.zip = signals.zip === true;
        const size = this.canvas.width, g = this.canvas.getContext("2d");
        this.#renderer.wear = this.look.outfit ? wear(this.look.outfit) : null;
        this.#renderer.draw(size, lib, scheme, player);
        if (!this.#renderer.lost) {
          this.#last = clock; this.canvas.dataset.renderer = "3d";
          g.setTransform(1, 0, 0, 1, 0, 0); g.clearRect(0, 0, size, size); g.drawImage(this.#renderer.canvas, 0, 0);
          if (this.#renderer.zipLine) {
            const [a, b] = this.#renderer.zipLine;
            g.strokeStyle = "#777"; g.lineWidth = Math.max(2, size / 100); g.beginPath(); g.moveTo(...a); g.lineTo(...b); g.stroke();
            for (let i = 0; i <= 8; i++) { const x = a[0] + (b[0]-a[0])*i/8, y = a[1] + (b[1]-a[1])*i/8; g.beginPath(); g.moveTo(x,y-size/160); g.lineTo(x,y+size/160); g.stroke(); }
          }
          return;
        }
      } catch (e) { this.#fail(e); }
    }
    this.canvas.dataset.renderer = "compact";
    this.#compact.name = this.name; this.#compact.since = this.since;
    this.#compact.draw(clock, still);
  }
  dispose() { this.#generation++; this.look = this.#model = this.#player = this.#loading = undefined; this.#renderer?.dispose(); this.#renderer = undefined; }
}

/** Ten still pictures in one scheme, as stills() makes them. */
export function pictures(scheme, size, picture, active = () => !document.hidden) {
  return stills(Array.from({ length: 10 }, (_, i) => ({ id: i + 1, scheme })), size, picture, active);
}

/**
 * Still pictures of `looks` ({ id, scheme }), from one WebGL context that is freed
 * afterwards. A scheme is a name in the library, or `{ colors }` for colors of its own.
 * `picture(id, canvas, solid, index)` is called for each in turn, and returns false to
 * stop. A bear that cannot be drawn in 3D gets the compact one, in the bear's original
 * colors unless the scheme is a name. This fetches the models of `looks`, so call it
 * only when the pictures are wanted.
 */
export async function stills(looks, size, picture, active) {
  if (!looks.length) return;
  if (!active()) return;
  let renderer, assets;
  try {
    assets = await shared();
    if (!active()) return;
    renderer = new BearRenderer(document.createElement("canvas"), assets.props);
  } catch { /* Compact pictures. */ }
  for (const [index, { id, scheme }] of looks.entries()) {
    if (!active()) break;
    const canvas = document.createElement("canvas"); canvas.width = canvas.height = size;
    let solid = false;
    try {
      if (!renderer) throw Error("No 3D");
      const model = await loadBear(id);
      if (!active()) break;
      renderer.use(model);
      renderer.draw(size, assets.lib, typeof scheme === "string" ? assets.schemes.find(s => s.name === scheme) : scheme,
        settled(assets.lib, model.h, "idle"));
      if (renderer.lost) throw Error("WebGL context lost");
      canvas.getContext("2d").drawImage(renderer.canvas, 0, 0); solid = true;
    } catch {
      if (!active()) break;
      const compact = new Stage(canvas); compact.select({ bear: id, scheme }); compact.draw(0.5, true);
    }
    if (!active() || picture(id, canvas, solid, index) === false) break;
    await new Promise(resolve => setTimeout(resolve)); // Let the page answer between bears.
  }
  renderer?.dispose();
}

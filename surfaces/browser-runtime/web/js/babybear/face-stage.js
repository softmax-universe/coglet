// Reusable face renderer: no account, conversation, audio or ownership machinery.
// The caller owns the clock, compact pose and visibility. Models load only on draw.
import { Stage3D } from './bear-stage.js';
import { draw } from './draw.js';
export class FaceStage {
  #stage; #name; #choice; #instance;
  constructor(canvas, ready) { this.canvas = canvas; this.#stage = new Stage3D(canvas, ready); }
  select(choice) { this.#choice = choice; this.#stage.select(choice); }
  pause() { this.#stage.pause(); }
  dispose() { this.#stage.dispose(); this.#name = undefined; }
  draw(clock, still, pose, { name = pose.name, instance, gaze = [0, 0], level = null } = {}) {
    if (this.#stage.look === undefined) this.#stage.select(this.#choice);
    // A repeated beat is a new playback even when its name is unchanged.
    if (name !== this.#name || instance !== this.#instance) {
      this.#name = name; this.#instance = instance; this.#stage.show(name, clock);
    }
    this.#stage.draw(clock, still, level, { gaze, zip: pose.zip, held: true });
    if (this.canvas.dataset.renderer !== '3d') {
      // Preserve exact legacy expression timing, gaze and zip during fallback.
      draw(this.canvas.getContext('2d'), pose);
    }
  }
}

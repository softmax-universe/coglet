// Rendering-only seam: no runtime, presence, talk key, microphone or speech.
// A replacement renderer implements select(choice), show(name), draw(clock, still).
import { draw } from "./draw.js";
import { poseOf } from "./pose.js";
import { appearance } from "./selection.js";
import { behaviors } from "./catalog.js";
export class Stage {
  constructor(canvas) { this.canvas = canvas; this.select({ bear: 1, scheme: "original" }); this.show("idle"); }
  select(choice) { this.look = appearance(choice); }
  show(name) { this.name = name; this.since = performance.now() / 1000; }
  draw(clock, still = false) {
    let name = this.name, elapsed = clock - this.since;
    const expression = behaviors[name] ?? behaviors.idle;
    if (!["idle", "thinking", "speaking"].includes(name) && elapsed >= expression.dur) {
      this.show("idle"); name = "idle"; elapsed = 0;
    }
    const pose = poseOf(behaviors[name] ?? behaviors.idle, still ? .5 : elapsed, still ? .5 : clock);
    // Resting portraits are calm and open-eyed, never a blink frozen by Reduce Motion.
    if (name === "idle") Object.assign(pose, { eyeL: "open", eyeR: "open", openL: 1, openR: 1, lid: 0 });
    draw(this.canvas.getContext("2d"), { ...pose, appearance: this.look });
  }
}

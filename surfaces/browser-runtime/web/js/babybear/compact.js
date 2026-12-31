import { Player } from "./pose.js";
import { behaviors, sequences, signatures } from "./catalog.js";

/** Existing expressions keep their timings; added behaviors use compact BearKit projections. */
export class CompactPlayer {
  #player; #sequence; #voice; #library; #state = "idle"; #since = 0;
  #step; #bear = 1; #attention;
  get rendering() { return this.#attention ?? this.#step ?? this.showing; }
  get instance() { return (this.#attention ? this.#voice : this.#step ? this.#sequence : this.#player).instance; }
  constructor(legacy) {
    // Legacy names own both classification and expiry, even when their beat
    // duration comes from the expression's v2 block rather than from _beats.
    const addedBeats = Object.fromEntries(Object.entries(behaviors._beats)
      .filter(([name]) => !Object.hasOwn(legacy, name)));
    this.#library = { ...behaviors, ...legacy,
      _aliases: { ...behaviors._aliases, ...legacy._aliases },
      _beats: { ...addedBeats, ...legacy._beats } };
    this.#player = new Player(this.#library);
    this.#sequence = new Player(this.#library);
    this.#voice = new Player(this.#library);
  }
  get showing() { return this.#attention ?? this.#player.showing; }
  select(bear) { this.#bear = bear; this.#step = undefined; }
  show(name, clock) {
    name = this.#library._aliases[name] ?? name;
    if (!Object.hasOwn(this.#library, name) || name.startsWith("_")) name = "idle";
    // One-shot beats overlay the persistent state without restarting its wait clock.
    const beat = Object.hasOwn(this.#library._beats, name) || this.#library._v2_beats.includes(name);
    if (!beat) {
      if (this.#state !== name) { this.#since = clock; this.#step = undefined; }
      this.#state = name;
    }
    this.#player.show(name, clock);
  }
  pose(clock, still = false, attention) {
    // Speech/listening must never be obscured by a gesture or a wait antic.
    if (attention) {
      if (attention !== this.#attention) this.#voice.show(attention, clock);
      this.#attention = attention;
      return this.#voice.pose(clock, still);
    }
    this.#attention = undefined;
    // Advance the underlying player first so it alone owns beat expiry, including
    // automatic idle antics. A live beat takes priority over compact projections.
    const pose = this.#player.pose(clock, still);
    if (this.#player.playingBeat) { this.#step = undefined; return pose; }
    let name = this.#state, elapsed = clock - this.#since;
    // Waiting for an answer is not evidence of actual work.
    if (name === "thinking" && elapsed >= 10) { name = "long-wait"; elapsed -= 10; }
    if (name === "working" && elapsed >= 10) { name = "long-work"; elapsed -= 10; }
    if (sequences[name]) {
      const steps = sequences[name], length = steps.reduce((n, row) => n + row[1], 0);
      let time = (still ? .5 : elapsed) % length;
      for (const [step, duration] of steps) {
        if (time < duration) { name = step; break; }
        time -= duration;
      }
    }
    if (name === "thinking") name = signatures[this.#bear] ?? name;
    if (name !== this.#state) {
      if (this.#step !== name) { this.#sequence.show(name, clock); this.#step = name; }
      return { ...this.#sequence.pose(clock, still), name: this.#state };
    }
    this.#step = undefined;
    return pose;
  }
}

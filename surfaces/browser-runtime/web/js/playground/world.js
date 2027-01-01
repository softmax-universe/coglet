// The playground's world: what is in it, how a person changes it with the pointer, the
// keyboard and the controls, and how their Cogent does with a fixed set of actions.
//
// The Cogent's actions are lines of text from a model that has read whatever is on the
// page. `act` carries out only what is listed in `offers`, and nothing here can leave the
// page, open anything, or adopt on somebody's behalf.
import { BOX, DEFS, DEN, FIELD, FLOOR_LAMP, LAMP, PICTURES, PLAYER, TOYS, TREE } from "./art.js";
import { play, tunes } from "./music.js";
import { Paw } from "./paw.js";
import { backdrop, dayPart, paint, Weather, WEATHERS } from "./sky.js";
import { TEXTS } from "./texts.js";
import { Geometry } from "./geometry.js";

export const FEELINGS = ["happy", "laughing", "love", "surprised", "sad", "sleepy", "confused", "wink", "starstruck",
  "shy", "dizzy", "scared", "singing", "yes", "no", "hello", "wiggle", "bop", "yawn", "sneeze"];
/** What a model says for a face it has under another name. */
const LIKE = { warm: "love", cozy: "love", grateful: "love", proud: "happy", helpful: "happy", calm: "happy", excited: "starstruck", amazed: "starstruck",
  curious: "confused", thoughtful: "confused", embarrassed: "shy", amused: "laughing", playful: "wink", cheeky: "wink", nervous: "scared", tired: "sleepy", dance: "bop" };
const SIZES = { small: 0.6, normal: 1, big: 1.7 };
/** How the Cogent talks about this page, from what the model did without being told. */
const MANNERS = `How to answer here:
- What you say is in the language of the person's last message, unless they want you to speak another. Only the words in write and note lines are in the language they ask for. To “Turn it into Spanish.” you say “Here it is in Spanish.”, not “Claro.”
- Mention what their pointer is on only if they ask what something is, or say this, that or here. Then answer about that one thing, not about those it was on before.
- Never say positions in numbers. Say next to the honey, up in the sky, on the grass.
- When they ask about something, or for one change, leave the other things where they are.
- They see either the world or the text, not both. Reading, marking, notes and rewriting a text show them the text. For something to look at, stay in the world, or do one of the two in an answer.`;
const THINGS = { ...TOYS, ...PICTURES };
const START = {
  place: "field", hour: 18.7, weather: "clear", lamp: false, tune: "off", hat: null,
  things: Object.fromEntries(Object.entries(THINGS).map(([id, { at }]) => [id, at])),
  sizes: {}, // of things that are not of their normal size
  resting: {}, placements: {}, // contact and its relation; optional in older saved worlds
  text: "bees", own: "", marks: [], notes: [], words: {}, name: "", deeds: [],
  secret: [], // notes and spots of `words` that may hold what the person pasted
};
const MOST = { notes: 4, marks: 8, deeds: 6, note: 280, own: 6000, log: 14, words: 4000, sign: 400, copy: 11_000, told: 11_600 };
const PLACES = "Positions are X Y: X from 0 left to 100 right, Y from 0 at the top of the sky to 100 in front. The ground begins at Y 60, and things above it float.";
export const NAME = /^[\p{L}\p{N}][\p{L}\p{N} '’-]{0,23}$/u;
/** Where words can be replaced: a sign of the page, or a part of a text. */
const SPOT = /^((ours|theirs|home) (sign|intro)|page reading|(bees|octopus|voyager) title|(bees|octopus|voyager|own) \d{1,2})$/;
/** A text in paragraphs. Of what somebody pasted, a long one is several, at the ends of
 *  sentences, because the Cogent rewrites one with each action. */
const LONG = 800;
function parts(text, pasted) {
  const all = text.split(/\n\s*\n/);
  if (!pasted) return all;
  return all.flatMap((each) => {
    const made = [""];
    for (const sentence of each.split(/(?<=[.!?]["'”’»)\]]*\s+|[。！？\n])(?=\S)/)) {
      for (let rest = [...sentence]; rest.length;) {
        const space = rest.length > LONG ? rest.lastIndexOf(" ", LONG) + 1 : 0;
        const some = rest.splice(0, space || LONG).join("");
        if (made.at(-1) && made.at(-1).length + some.length > LONG) made.push("");
        made[made.length - 1] += some;
      }
    }
    return made.map((one) => one.trim()).filter((one, i) => one || !i);
  });
}
/** Words without the quotation marks that a model puts around them. */
const bare = (words) => /^["“„«]([^"“”„«»]+)["“”»]$/.exec(words)?.[1].trim() || words;
const bytes = (text) => new TextEncoder().encode(text).length;
const within = (value, low, high) => Math.min(high, Math.max(low, value));
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const $ = (id) => document.getElementById(id);

/** A saved world, or a new one where something in it makes no sense. It comes from the
 *  browser's storage or from the Cogent, which may have an older one. */
function sound(saved) {
  const state = structuredClone(START), s = saved ?? {}, text = (v, most) => typeof v === "string" ? v.slice(0, most) : undefined;
  if (Number.isFinite(s.hour)) state.hour = within(s.hour, 0, 24);
  if (WEATHERS.includes(s.weather)) state.weather = s.weather;
  if (typeof s.lamp === "boolean") state.lamp = s.lamp;
  if (Object.hasOwn(THINGS, s.hat ?? "")) state.hat = s.hat;
  for (const id of Object.keys(THINGS)) {
    const at = s.things?.[id];
    if (Array.isArray(at) && at.length === 2 && at.every(Number.isFinite)) state.things[id] = [within(at[0], 2, 98), within(at[1], 6, 96)];
  }
  for (const id of Object.keys(THINGS)) {
    if (["small", "big"].includes(s.sizes?.[id])) state.sizes[id] = s.sizes[id];
    const p = s.placements?.[id];
    if (state.hat !== id && ["on", "beside"].includes(p?.relation) &&
      (["player", "string", "lamp"].includes(p.target) || Object.hasOwn(THINGS, p.target ?? "")) && p.target !== id &&
      ["den", "field"].includes(p.place)) state.placements[id] = { relation: p.relation, target: p.target, place: p.place };
  }
  state.own = text(s.own, MOST.own) ?? "";
  if (Object.hasOwn(TEXTS, s.text ?? "") || (s.text === "own" && state.own)) state.text = s.text;
  if (NAME.test(s.name ?? "")) state.name = s.name;
  for (const [spot, words] of Object.entries(s.words ?? {}).slice(0, 120)) {
    if (SPOT.test(spot) && text(words, MOST.words)?.trim()) state.words[spot] = text(words, MOST.words);
  }
  for (const [list, most] of [["marks", MOST.note], ["notes", MOST.note], ["deeds", 60]]) {
    if (Array.isArray(s[list])) state[list] = s[list].map((v) => text(v, most)).filter(Boolean).slice(0, MOST[list]);
  }
  if (Array.isArray(s.secret)) state.secret = s.secret.filter((v) => state.notes.includes(v) || Object.hasOwn(state.words, v ?? ""));
  return state;
}

/** Fires `did` with `{who, what, thing}` for whatever happens, `who` being "you" or
 *  "cogent", and `change` when there is something to save. */
export class World extends EventTarget {
  state = sound();
  home = false; // whether the Cogent has been adopted
  #alone = false; #yours = true; // see `guest`
  #world = $("world"); #things = {}; #log = []; #weather; #paw = new Paw(); #turn = Promise.resolve();
  #geometry = new Geometry(this.#world, this.#things, Object.keys(PICTURES));
  #bear; #signs = new Map(); // each element that has words of its own, and those

  constructor(bear) {
    super();
    this.#bear = bear;
    document.body.insertAdjacentHTML("afterbegin", DEFS);
    $("sky").innerHTML = backdrop();
    $("tree").innerHTML = TREE;
    $("player").innerHTML = PLAYER;
    $("box").insertAdjacentHTML("afterbegin", BOX);
    this.#weather = new Weather($("weather-over"));
    for (const [id, thing] of Object.entries(THINGS)) this.#place(id, thing);
    for (const sign of document.querySelectorAll("[data-words]")) this.#signs.set(sign, sign.textContent);
    this.#controls();
    this.#reading();
    this.load();
    new ResizeObserver(() => this.#reflow()).observe(this.#world);
  }

  /** Show `saved`, or the world as it is in the beginning. */
  load(saved) {
    play("off");
    this.state = sound(saved);
    if (this.home) this.state.place = saved?.place === "field" ? "field" : "den";
    this.#show();
    this.#tune(false);
  }

  /** Whether the Cogent is not here, because the person's own bear is. Then nobody wears
   *  anything, and there is no paw. `yours` is whether that bear speaks for this Cogent all
   *  the same. */
  guest(alone, yours) {
    this.#alone = alone;
    this.#yours = !alone || yours;
    this.#say();
    if (alone && this.state.hat) { this.#wear(null); this.dispatchEvent(new Event("change")); }
  }

  // ------------------------------------------------------------------ what it looks like

  #place(id, { about, art, size = 8.6, caption, tilt }) {
    const element = document.createElement("button");
    element.type = "button";
    element.className = caption ? "thing picture" : "thing";
    element.dataset.thing = id;
    element.setAttribute("aria-label", `${about.replaceAll("you", "the Cogent")}. Move it with the arrow keys, and change its size with plus and minus.`);
    element.style.setProperty("--size", size);
    element.innerHTML = caption
      ? `<span class="photo" style="--tilt: ${tilt}deg"><svg viewBox="0 0 120 100" aria-hidden="true">${art}</svg><canvas width="180" height="180"></canvas><b>${caption}</b></span>` : art;
    $("things").append(this.#things[id] = element);
    let grip;
    element.addEventListener("pointerdown", (event) => {
      if (event.button) return;
      element.setPointerCapture(event.pointerId);
      const [x, y] = this.#point(event), [ax, ay] = this.#at(id);
      grip = { dx: ax - x, dy: ay - y, from: [ax, ay], moved: false };
      element.classList.add("held");
    });
    element.addEventListener("pointermove", (event) => {
      if (!grip) return;
      const [x, y] = this.#point(event);
      const to = [within(x + grip.dx, 2, 98), within(y + grip.dy, 6, 96)], [ax, ay] = this.#at(id);
      if (!grip.moved && Math.hypot(to[0] - ax, to[1] - ay) < 0.6) return;
      grip.moved = true;
      if (this.state.hat === id) this.#wear(null);
      this.state.things[id] = to;
      this.#lay(id);
      $("box").classList.toggle("over", this.#onBear(event));
    });
    const drop = (event) => {
      if (!grip) return;
      const { moved, from } = grip;
      grip = undefined;
      element.classList.remove("held");
      $("box").classList.remove("over");
      if (event.type === "pointercancel") return;
      if (!moved) return this.#do("you", { what: "hop", thing: id });
      this.#do("you", this.#onBear(event) ? { what: "wear", thing: id } : { what: "move", thing: id, from });
    };
    element.addEventListener("pointerup", drop);
    element.addEventListener("pointercancel", drop);
    element.addEventListener("click", (event) => { if (!event.detail) this.#do("you", { what: "hop", thing: id }); });
    element.addEventListener("keydown", (event) => {
      const by = { "+": 1, "=": 1, "-": -1 }[event.key], sizes = Object.keys(SIZES);
      if (by && !event.ctrlKey && !event.metaKey) {
        const to = sizes[sizes.indexOf(this.state.sizes[id] ?? "normal") + by];
        if (to) this.#do("you", { what: "size", thing: id, to });
        return;
      }
      const step = { ArrowLeft: [-2, 0], ArrowRight: [2, 0], ArrowUp: [0, -2], ArrowDown: [0, 2] }[event.key];
      if (!step) return;
      event.preventDefault();
      const [x, y] = this.state.things[id];
      this.state.things[id] = [within(x + step[0], 2, 98), within(y + step[1], 6, 96)];
      this.#lay(id);
      clearTimeout(element.settled);
      element.settled = setTimeout(() => this.#do("you", { what: "move", thing: id }), 600);
    });
  }

  #point(event) {
    const box = this.#world.getBoundingClientRect();
    return [(event.clientX - box.left) / box.width * 100, (event.clientY - box.top) / box.height * 100];
  }
  /** Where a thing is, also while the bear has it on its head. */
  #at(id) {
    if (this.state.hat !== id) return this.state.things[id];
    const { left, top, width, height } = this.#things[id].getBoundingClientRect();
    return this.#point({ clientX: left + width / 2, clientY: top + height / 2 });
  }
  #onBear({ clientX, clientY }) {
    const { left, right, top, bottom } = this.#bear.head();
    return clientX > left && clientX < right && clientY > top - 40 && clientY < bottom;
  }

  // A changed support no longer verifies contact, even for a stack of things.
  // Clear relations too, so resize/load cannot later snap dependents back onto it.
  #unrest(id) {
    const changed = new Set([id]);
    for (const target of changed) {
      for (const [thing, p] of Object.entries(this.state.placements)) {
        if (p.target === target) changed.add(thing);
      }
    }
    for (const thing of changed) {
      delete this.state.resting[thing]; delete this.state.placements[thing];
      this.#things[thing].classList.remove("resting");
    }
  }

  // Keep drawn supports still while something rests on them (including the horn's
  // musical sway). This is derived UI state, never another saved placement format.
  #supports() {
    const targets = new Set(Object.values(this.state.placements).filter(p => p.relation === "on").map(p => this.#geometry.target(p.target)));
    for (const e of [$("player"), $("lamp"), ...Object.values(this.#things)]) e.classList.toggle("supporting", targets.has(e));
    const layer = (id, seen = new Set()) => {
      const base = Math.round(this.state.things[id][1]), p = this.state.placements[id];
      if (!p || p.relation !== "on" || !this.#things[p.target] || seen.has(id)) return base;
      seen.add(id);
      return Math.max(base, layer(p.target, seen) + 1);
    };
    for (const [id, e] of Object.entries(this.#things)) e.style.zIndex = layer(id);
  }

  /** Things farther back are smaller, and those above the ground float. */
  #lay(id, restore = false) {
    const [x, y] = this.state.things[id], element = this.#things[id];
    if (!restore) this.#unrest(id);
    element.classList.toggle("resting", this.state.resting[id] === true);
    element.style.left = `${x}%`;
    element.style.top = `${y}%`;
    const picture = Object.hasOwn(PICTURES, id);
    element.style.setProperty("--depth", picture || y < 60 ? 1 : 0.72 + (y - 60) / 36 * 0.5);
    element.style.setProperty("--grown", SIZES[this.state.sizes[id] ?? "normal"]);
    element.setAttribute("aria-description", this.state.sizes[id] ?? "");
    element.style.zIndex = Math.round(y);
    element.classList.toggle("floats", y < 60);
    this.#supports();
  }

  #wear(id) {
    if (this.#alone) id = null;
    const before = this.state.hat;
    this.state.hat = id;
    document.body.classList.toggle("hatted", Boolean(id));
    for (const each of [before, id]) {
      if (!each) continue;
      const element = this.#things[each], worn = each === id;
      element.classList.toggle("worn", worn);
      if (worn) { this.#unrest(each); $("hat").append(element); }
      else { $("things").append(element); this.#lay(each); }
    }
  }

  #show() {
    const { state } = this, world = this.#world;
    world.dataset.place = state.place;
    document.body.classList.toggle("home", this.home);
    $("land").innerHTML = state.place === "den" ? DEN : FIELD;
    $("lamp").innerHTML = state.place === "den" ? FLOOR_LAMP : LAMP;
    for (const id of Object.keys(THINGS)) this.#lay(id, true);
    this.#wear(state.hat);
    this.#sky(); this.#air(); this.#light();
    this.#read(); this.#say(); this.#notes(); this.papers();
    this.#reflow();
  }
  // Restore relations against this layout, not coordinates from a different screen.
  // Visit targets first; corrupt/cyclic saves or relations that no longer fit lose contact.
  #reflow() {
    // A hidden tab has no geometry. Keep saved relations until ResizeObserver
    // reports the rendered world again; zero-size goals would erase them.
    if (!this.#world.clientWidth || !this.#world.clientHeight) return;
    const { placements, resting } = this.state, visiting = new Set(), done = new Set();
    const restore = (id) => {
      if (done.has(id)) return;
      const p = placements[id];
      const clear = () => { delete placements[id]; delete resting[id]; this.#lay(id, true); };
      if (visiting.has(id)) {
        for (const each of visiting) { delete placements[each]; delete resting[each]; this.#lay(each, true); }
        return;
      }
      if (!p || p.place !== this.state.place) { clear(); return; }
      visiting.add(id);
      if (placements[p.target]) restore(p.target);
      if (!placements[id]) return;
      resting[id] = true; this.#lay(id, true);
      for (let i = 0; i < 6; i++) {
        const to = this.#geometry.goal(id, p.relation, p.target);
        if (!this.#fits(to)) { clear(); break; }
        this.state.things[id] = to; this.#lay(id, true);
        const checked = this.#geometry.goal(id, p.relation, p.target);
        if (checked && Math.hypot(...checked.map((n, j) => n - to[j])) < 0.15) break;
        if (i === 5) clear();
      }
      visiting.delete(id); done.add(id);
    };
    for (const id of Object.keys(placements)) restore(id);
  }
  #fits(to) { return to && to.every((n, i) => Number.isFinite(n) && n >= (i ? 6 : 2) && n <= (i ? 96 : 98)); }
  #sky() {
    const { hour } = this.state;
    paint(this.#world, hour);
    $("hour").value = hour;
    const clock = `${Math.floor(hour) % 24}:${String(Math.floor(hour % 1 * 60)).padStart(2, "0")}`;
    $("clock").textContent = clock;
    $("hour").setAttribute("aria-valuetext", `${clock}, ${dayPart(hour)}`);
  }
  #air() {
    this.#world.dataset.weather = this.state.weather;
    this.#weather.set(this.state.weather);
    for (const each of $("weather").children) each.setAttribute("aria-pressed", each.value === this.state.weather);
  }
  #light() {
    this.#world.classList.toggle("lit", this.state.lamp);
    $("switch").setAttribute("aria-checked", this.state.lamp);
  }
  #tune(sounds = true) {
    const { tune } = this.state;
    if (sounds) play(tune);
    // A browser stays silent until a click, so after a reload the record waits.
    const on = sounds && tune !== "off";
    if (!sounds) this.state.tune = "off";
    this.#world.classList.toggle("music", on);
    for (const each of $("tunes").children) each.setAttribute("aria-pressed", on && each.value === tune);
  }

  #controls() {
    const buttons = (parent, names, label, pressed) => {
      for (const name of names) {
        const button = Object.assign(document.createElement("button"), { type: "button", value: name, textContent: name });
        button.addEventListener("click", () => pressed(button.ariaPressed === "true", name));
        $(parent).append(button);
      }
    };
    buttons("weather", WEATHERS, "Weather", (on, name) => { if (!on) this.#do("you", { what: "weather", to: name }); });
    buttons("tunes", tunes, "Record", (on, name) => this.#do("you", { what: "music", to: on ? "off" : name }));
    $("hour").addEventListener("input", () => { this.state.hour = Number($("hour").value); this.#sky(); });
    $("hour").addEventListener("change", () => this.#do("you", { what: "sky", to: this.state.hour }));
    for (const id of ["switch", "lamp"]) $(id).addEventListener("click", () => this.#do("you", { what: "lamp", to: !this.state.lamp }));
    $("player").addEventListener("click", () => this.#do("you", { what: "music", to: this.state.tune === "off" ? "waltz" : "off" }));
  }

  // ------------------------------------------------------------------------- reading

  #reading() {
    const tab = (id, title) => {
      const button = Object.assign(document.createElement("button"), { type: "button", value: id, textContent: title });
      button.addEventListener("click", () => this.#do("you", { what: "read", to: id }));
      $("titles").append(button);
    };
    for (const [id, { title }] of Object.entries(TEXTS)) tab(id, title);
    tab("own", "Something of yours");
    for (const each of document.querySelectorAll(".original")) each.addEventListener("click", () => this.#do("you", { what: "restore" }));
    $("own").addEventListener("input", () => {
      this.state.own = $("own").value.slice(0, MOST.own);
      this.state.marks = [];
      this.#forget("own ");
      this.#read(); this.#say();
      this.dispatchEvent(new Event("change"));
    });
  }
  /** A text as it reads now, in paragraphs. */
  #paragraphs(id = this.state.text, words = this.state.words) {
    return parts(id === "own" ? this.state.own : TEXTS[id].text, id === "own").map((own, i) => words[`${id} ${i + 1}`] ?? own);
  }
  /** The open text for the Cogent, in at most `room` bytes. If it is longer, what has not
   *  been rewritten comes first, and it is told what is missing. */
  #told(words, room) {
    const { text } = this.state, all = this.#paragraphs(text, words);
    if (bytes(all.join("\n\n")) <= room) return all.join("\n\n");
    const done = all.map((_, i) => Object.hasOwn(words, `${text} ${i + 1}`)), shown = new Set();
    for (const i of [...all.keys()].sort((a, b) => done[a] - done[b])) {
      room -= bytes(all[i]) + 10;
      if (room < 0 && shown.size) break;
      shown.add(i);
    }
    const told = [`It is long, so its ${all.length} paragraphs have numbers.`];
    for (let i = 0; i < all.length; i++) {
      if (shown.has(i)) { told.push(`(${i + 1}) ${all[i]}`); continue; }
      const from = i;
      while (i + 1 < all.length && !shown.has(i + 1) && done[i + 1] === done[from]) i++;
      told.push(`(${from + 1}) to (${i + 1}): ${done[from] ? "rewritten already, and not shown to you now" : "not shown to you now, but you see them once those before are rewritten"}. Do not make up what they say.`);
    }
    return told.join("\n\n");
  }
  get #text() { return this.#paragraphs().join("\n\n"); }
  #title(id, words = this.state.words) { return words[`${id} title`] ?? TEXTS[id].title; }
  /** Something was written. While there is a text of the person, it may be made of that,
   *  whichever text is open. */
  #wrote(what) {
    const { state } = this, rest = state.secret.filter((each) => each !== what && (state.notes.includes(each) || Object.hasOwn(state.words, each)));
    state.secret = state.own ? [...rest, what] : rest;
  }
  /** The notes and rewritten words that have nothing of the person's text, or only those
   *  that may have. */
  #written(secret) {
    const is = (each) => (this.state.secret.includes(each) || each.startsWith("own ")) === secret;
    return { notes: this.state.notes.filter(is), words: Object.fromEntries(Object.entries(this.state.words).filter(([spot]) => is(spot))) };
  }
  #forget(start) {
    for (const spot of Object.keys(this.state.words)) if (spot.startsWith(start)) delete this.state.words[spot];
  }
  /** The signs of the page that show now, by name. */
  get #shown() {
    const kinds = ["page", this.home ? this.#yours ? "home" : "" : this.#yours ? "ours" : "theirs"];
    return new Map([...this.#signs.keys()].map((sign) => [sign.dataset.words.split(" "), sign]).filter(([[kind]]) => kinds.includes(kind)).map(([[, name], sign]) => [name, sign]));
  }
  #say() {
    const { words } = this.state;
    for (const [sign, own] of this.#signs) sign.textContent = words[sign.dataset.words] ?? own;
    const signs = [...this.#shown.values()].some((sign) => words[sign.dataset.words]);
    for (const each of document.querySelectorAll(".original")) each.hidden = each.dataset.of === "world" ? !signs : !Object.keys(words).length;
  }
  #read() {
    const { text, marks, own } = this.state;
    const changed = Object.keys(this.state.words).some((spot) => spot.startsWith("own "));
    for (const each of $("titles").children) {
      each.setAttribute("aria-pressed", each.value === text);
      if (each.value !== "own") each.textContent = this.#title(each.value);
    }
    $("own").hidden = text !== "own";
    if ($("own").value !== own) $("own").value = own;
    $("text").hidden = text === "own" && !marks.length && !changed;
    const body = this.#text, found = marks.map((m) => body.indexOf(m)).flatMap((at, i) => at < 0 ? [] : [[at, at + marks[i].length]]).sort(([a], [b]) => a - b);
    const nodes = [];
    let at = 0;
    for (const [from, to] of found) {
      if (from < at) continue;
      nodes.push(body.slice(at, from), Object.assign(document.createElement("mark"), { textContent: body.slice(from, to) }));
      at = to;
    }
    $("text").replaceChildren(...nodes, body.slice(at));
  }
  #notes() {
    $("notes").replaceChildren(...this.state.notes.map((text, i) => {
      const note = document.createElement("li"), off = document.createElement("button");
      note.textContent = text;
      Object.assign(off, { type: "button", textContent: "×", ariaLabel: "Take this note down" });
      off.addEventListener("click", () => { this.state.notes.splice(i, 1); this.#notes(); this.dispatchEvent(new Event("change")); });
      note.append(off);
      return note;
    }));
  }

  // ------------------------------------------------------------------------- papers

  papers() {
    const { name, deeds } = this.state;
    if ($("name").value !== name && document.activeElement !== $("name")) $("name").value = name;
    for (const each of document.querySelectorAll("[data-name]")) each.textContent = name || each.dataset.name;
    $("deeds").replaceChildren(...Array.from({ length: Math.max(3, deeds.length) }, (_, i) =>
      Object.assign(document.createElement("li"), { textContent: deeds[i] ?? "", className: deeds[i] ? "" : "blank" })));
  }
  /** Whether it is a name. */
  call(name) {
    name = name.trim().replace(/\s+/g, " ");
    if (name && !NAME.test(name)) return false;
    this.state.name = name;
    this.papers();
    this.dispatchEvent(new Event("change"));
    return true;
  }
  #deed(text) {
    const { deeds } = this.state;
    if (deeds.includes(text) || deeds.length >= MOST.deeds) return;
    deeds.push(text);
    this.papers();
  }

  // ------------------------------------------------------------------- what happens

  /** Remembers what somebody did, for the next question. `quoted` are words of the page
   *  that go along only with a question. */
  saw(told, who = "the person", quoted = "") {
    this.#log.push({ at: Date.now(), text: `${who} ${told}`, quoted });
    this.#log.splice(0, this.#log.length - MOST.log);
  }
  /** Carries out one step, whoever does it, and tells about it. */
  #do(who, { what, thing, to, from }) {
    const { state } = this, element = this.#things[thing], cap = (s) => s[0].toUpperCase() + s.slice(1);
    let told, deed;
    switch (what) {
      case "move":
        if (to) { if (state.hat === thing) this.#wear(null); state.things[thing] = to; this.#lay(thing); }
        told = `${from ? `dragged ${thing} from ${from.map(Math.round).join(" ")}` : `moved ${thing}`} to ${state.things[thing].map(Math.round).join(" ")}`;
        deed = state.things[thing][1] < 45 && Object.hasOwn(TOYS, thing) ? `Hung the ${thing} in the sky` : "Rearranged the world";
        break;
      case "hop":
        element.classList.remove("hops"); void element.offsetWidth; element.classList.add("hops");
        told = who === "you" ? `clicked on ${thing}, and it hopped` : `made ${thing} hop`;
        break;
      case "size":
        if (to === "normal") delete state.sizes[thing]; else state.sizes[thing] = to;
        this.#lay(thing);
        told = `made ${thing} ${to === "normal" ? "its normal size again" : to}`;
        deed = { small: `Shrank the ${thing}`, big: `Grew a giant ${thing}` }[to];
        break;
      case "wear":
        this.#wear(thing);
        told = thing ? `put ${thing} on the Cogent's head` : "took the hat off the Cogent's head";
        if (thing) deed = Object.hasOwn(PICTURES, thing) ? "Wore a picture as a hat" : `Wore the ${thing} as a hat`;
        break;
      case "sky": {
        const before = dayPart(state.hour);
        state.hour = to; this.#sky();
        told = `turned the sky to ${$("clock").textContent}, ${dayPart(to)}`;
        deed = to >= 21 || to < 5 ? "Brought out the stars" : to < 11 ? "Raised the sun" : to >= 18 ? "Watched a sunset" : before === "night" ? "Turned night into day" : undefined;
        break;
      }
      case "weather":
        state.weather = to; this.#air();
        told = to === "clear" ? "cleared the weather" : `made ${to === "fireflies" ? "fireflies come out" : `it ${to}`}`;
        deed = { rain: "Got rained on", snow: "Made it snow", fireflies: "Called the fireflies" }[to];
        break;
      case "lamp":
        state.lamp = to; this.#light();
        told = `turned the lamp ${to ? "on" : "off"}`;
        break;
      case "music":
        state.tune = to; this.#tune();
        told = to === "off" ? "stopped the record" : `put on the ${to}`;
        if (to !== "off") deed = { lullaby: "Hummed a lullaby", waltz: "Danced a waltz", parade: "Held a parade" }[to];
        break;
      case "read":
        if (state.text !== to) { state.text = to; state.marks = []; this.#read(); }
        told = to === "own" ? "chose to paste a text of their own" : `opened “${TEXTS[to].title}”`;
        break;
      case "mark":
        state.marks = [...state.marks.filter((m) => m !== to), to].slice(-MOST.marks); this.#read();
        told = state.text === "own" ? "marked a passage in the person's text" : TEXTS[state.text].text.includes(to) ? `marked “${to.slice(0, 60)}”` : "marked a passage in the text";
        deed = state.text === "own" ? "Read something of yours" : `Read about ${{ bees: "dancing bees", octopus: "octopuses", voyager: "a record in space" }[state.text]}`;
        break;
      case "note":
        state.notes = [to, ...state.notes].slice(0, MOST.notes); this.#wrote(to); this.#notes();
        told = "pinned a note";
        deed = "Took notes";
        break;
      case "write": {
        const text = Boolean(thing.match(/title$|\d$/));
        state.words[thing] = to; this.#wrote(thing); this.#read(); this.#say();
        told = text ? `rewrote ${thing.endsWith("title") ? "the title" : "a paragraph"} of the text` : `rewrote the ${thing.split(" ")[1]}`;
        deed = "Rewrote this page";
        break;
      }
      case "restore":
        state.secret = state.secret.filter((each) => !Object.hasOwn(state.words, each));
        state.words = {}; state.marks = []; this.#read(); this.#say();
        told = "put the original words back";
        break;
      case "name":
        this.call(to);
        told = `wrote the name ${to} on the papers`;
        break;
      case "look":
        $({ world: "world", text: "reading", papers: this.home ? "homes" : "papers", homes: "homes" }[to]).scrollIntoView({ behavior: calm.matches ? "auto" : "smooth", block: "center" });
        told = `looked at the ${to}`;
        break;
      case "go":
        state.place = to; this.#show();
        told = `went to the ${to}`;
        break;
    }
    if (deed && this.#yours) this.#deed(deed);
    this.saw(told, who === "you" ? "the person" : "you");
    this.dispatchEvent(new CustomEvent("did", { detail: { who, what, thing, to, told: cap(told) } }));
    this.dispatchEvent(new Event("change"));
  }

  // -------------------------------------------------------------- what the Cogent can do

  /** Every action: how the Cogent is told to write it, and what makes a step of its
   *  words, or nothing if they make no sense. `at` is where its paw goes. */
  #offers = {
    inspect: { how: "inspect (read the live room again)", step: (args) => !args.length && { what: "inspect" } },
    place: { how: "place THING on|beside TARGET (player|string|lamp or a THING)", step: ([thing, relation, target, extra]) => !extra && this.#isThing(thing) && ["on", "beside"].includes(relation) && this.#geometry.goal(thing, relation, target) && { what: "place", thing, relation, target } },
    move: { how: "move THING X Y", step: ([thing, x, y]) => this.#isThing(thing) && x !== undefined && Number.isFinite(+x) && Number.isFinite(+(y ?? NaN))
      && { what: "move", thing, to: [within(+x, 2, 98), within(+y, 6, 96)] } },
    hop: { how: "hop THING", step: ([thing]) => this.#isThing(thing) && { what: "hop", thing } },
    size: { how: `size THING ${Object.keys(SIZES).join("|")}`, step: ([thing, to]) => this.#isThing(thing) && Object.hasOwn(SIZES, to ?? "") && { what: "size", thing, to } },
    wear: { how: "wear THING, or: wear nothing (on your own head)", step: ([thing]) => thing === "nothing" ? { what: "wear", thing: null } : this.#isThing(thing) && { what: "wear", thing } },
    sky: { how: "sky HOUR (0 to 24, also 6.5)", at: "hour", step: ([hour]) => hour !== undefined && Number.isFinite(+hour) && { what: "sky", to: within(+hour, 0, 24) } },
    weather: { how: WEATHERS.map((w) => `weather ${w}`).join(" | "), at: "weather", step: ([to]) => WEATHERS.includes(to) && { what: "weather", to } },
    lamp: { how: "lamp on | lamp off", at: "switch", step: ([to]) => ["on", "off"].includes(to) && { what: "lamp", to: to === "on" } },
    music: { how: [...tunes, "off"].map((t) => `music ${t}`).join(" | "), at: "tunes", step: ([to]) => [...tunes, "off"].includes(to) && { what: "music", to } },
    read: { how: Object.keys(TEXTS).map((t) => `read ${t}`).join(" | "), at: "titles", step: ([to]) => Object.hasOwn(TEXTS, to ?? "") && { what: "read", to } },
    mark: { how: "mark WORDS (highlights a short passage; copy the words exactly from the text that is open)", at: "reading", step: (_, rest) => {
      // The Cogent sees [ as (, see guests/talk.rs.
      const plain = (s) => s.toLowerCase().replace(/[“”„]/g, "\"").replace(/[’‘]/g, "'").replaceAll("[", "(").replace(/\s/g, " ");
      const words = plain(rest.replace(/^["“]|["”]$/g, "")), at = words.length > 2 ? plain(this.#text).indexOf(words) : -1;
      return at >= 0 && words.length <= MOST.note && { what: "mark", to: this.#text.slice(at, at + words.length) };
    } },
    note: { how: "note WORDS (pins a note of yours next to the text, for summaries; at most 280 characters)", at: "notes", step: (_, rest) => rest && { what: "note", to: bare(rest).slice(0, MOST.note).toWellFormed() } },
    write: { how: "write WHERE WORDS (replaces words that are on the page, to translate or rewrite them; WHERE is a sign's name, or for the text that is open: title, or the number of a paragraph from 1. One action for each, with all its words on that line. For a whole text write its title, if it has one, and every paragraph)", step: ([where], rest) => {
      const { text } = this.state, sign = this.#shown.get(where), to = (sign || where === "title" ? bare : String)(rest.replace(/^\S+\s*/, "")).slice(0, sign ? MOST.sign : MOST.words).toWellFormed();
      const spot = sign ? sign.dataset.words : where === "title" ? text !== "own" && `${text} title` : /^[1-9]\d?$/.test(where ?? "") && +where <= this.#paragraphs().length && `${text} ${where}`;
      return spot && to && { what: "write", thing: spot, to };
    } },
    restore: { how: "restore (puts all the original words back)", step: () => ({ what: "restore" }) },
    name: { how: "name NAME (writes your name on the papers; only one that the person chose)", at: "name", step: (_, rest) => !this.home && NAME.test(rest) && { what: "name", to: rest } },
    look: { how: "look world | look text | look papers | look homes (scrolls there)", step: ([to]) => (["world", "text"].includes(to) || (this.#yours && to === (this.home ? "homes" : "papers"))) && { what: "look", to } },
    go: { how: "go den | go field", step: ([to]) => this.home && ["den", "field"].includes(to) && { what: "go", to } },
    feel: { how: `feel ${FEELINGS.join("|")} (your face)`, step: ([to]) => {
      const face = Object.hasOwn(LIKE, to ?? "") ? LIKE[to] : to;
      return FEELINGS.includes(face) && { what: "feel", to: face };
    } },
  };
  #offered(word) { return word !== (this.home ? "name" : "go") && !(this.#alone && ["wear", "feel"].includes(word)) && !(!this.#yours && word === "name"); }
  get #actions() { return Object.entries(this.#offers).filter(([word]) => this.#offered(word)).map(([, { how }]) => `- ${this.#yours ? how : how.replace(" | look papers | look homes", "")}`).join("\n"); }
  get #thingsNow() {
    return Object.entries(THINGS).map(([id, { about }]) =>
      `- ${id}: ${about}, ${this.state.hat === id ? "on your head" : `at ${this.state.things[id].map(Math.round).join(" ")}`}${this.state.sizes[id] ? `, ${this.state.sizes[id]}` : ""}`).join("\n");
  }
  /** What another bear, or a person, has to know to write actions. */
  guide() { return `${PLACES}\n\nLive DOM:\n${this.snapshot()}\n\nThings:\n${this.#thingsNow}\n\nActions:\n${this.#actions}`; }
  #isThing(id) { return Object.hasOwn(THINGS, id ?? ""); }

  /** One line of the Cogent as a step, or undefined. */
  #parse(line) {
    const [, word, rest] = /^([a-z]+)\s*(.*)$/s.exec(line.trim()) ?? [];
    if (!Object.hasOwn(this.#offers, word ?? "") || !this.#offered(word)) return undefined;
    return this.#offers[word].step(rest.toLowerCase().split(/\s+/).filter(Boolean), rest.trim()) || undefined;
  }

  // For the page tools (tools.js).
  get actions() { return this.#actions; }
  signs() { return new Map([...this.#shown].map(([name, sign]) => [name, this.state.words[sign.dataset.words] ?? this.#signs.get(sign)])); }
  textOf(id) {
    if (id !== "own" && !Object.hasOwn(TEXTS, id ?? "")) return undefined;
    return { title: id === "own" ? "the person's own" : this.#title(id), text: this.#paragraphs(id).join("\n\n") };
  }
  /** Where each fixed landmark is, by its middle at the foot, in world X Y. */
  spots() {
    const all = { tree: $("tree"), player: $("player"), lamp: $("lamp"), string: $("line") };
    return Object.fromEntries(Object.entries(all).filter(([, e]) => e.checkVisibility()).map(([name, element]) => {
      const { left, right, bottom, top } = element.getBoundingClientRect();
      return [name, this.#point({ clientX: (left + right) / 2, clientY: name === "string" ? top : bottom })];
    }));
  }

  /** Carries out what the Cogent wrote, one step after the other, with its paw. Each line
   *  is read when its turn comes, as it may be about what the one before it changed.
   *  Resolves to the lines that made no sense or were refused when the page hid. */
  act(lines, live = () => true) {
    const pace = lines.length > 5 ? 0.5 : lines.length > 2 ? 0.75 : 1;
    // Watch from submission, including time queued behind another batch. Once hidden,
    // this batch must not resume its remaining steps even if the page becomes visible.
    let stopped = document.hidden;
    const visibility = () => { stopped ||= document.hidden; };
    document.addEventListener("visibilitychange", visibility);
    const all = this.#turn.then(async () => {
      const missed = [];
      for (const [index, line] of lines.entries()) {
        if (stopped || document.hidden || !live()) { missed.push(...lines.slice(index)); break; }
        const step = this.#parse(line);
        if (!step) { missed.push(line); continue; }
        try { await this.#perform(step, pace); }
        catch (error) { missed.push(line); console.warn("the Cogent's step failed:", error); }
      }
      if (!stopped && !document.hidden) await this.#paw.rest();
      return missed;
    }).finally(() => document.removeEventListener("visibilitychange", visibility));
    this.#turn = all.catch(() => {});
    return all;
  }
  async #perform(step, pace) {
    if (step.what === "inspect") {
      this.snapshot();
      this.saw("inspected the live room (fresh boxes appear with the next page description)", "you");
      return;
    }
    if (step.what === "place") {
      // Measure at execution, not when the request was made. A resize or earlier action
      // may have changed both the target and the thing's depth-dependent dimensions.
      const { thing, relation, target } = step;
      for (let attempt = 0; attempt < 6; attempt++) {
        const to = this.#geometry.goal(thing, relation, target);
        if (!this.#fits(to)) throw new Error("placement does not fit");
        await this.#perform({ what: "move", thing, to }, pace);
        await new Promise(requestAnimationFrame);
        const checked = this.#geometry.goal(thing, relation, target);
        if (checked && Math.hypot(...checked.map((n, i) => n - this.state.things[thing][i])) < 0.15) {
          this.state.placements[thing] = { relation, target, place: this.state.place };
          this.state.resting[thing] = true;
          this.#things[thing].classList.add("resting");
          this.#supports();
          this.dispatchEvent(new Event("change")); // Save contact as well as coordinates.
          this.saw(`checked ${thing} ${relation} ${target} against the live DOM`, "you");
          return;
        }
      }
      throw new Error("placement could not be verified");
    }
    const { what, thing, to } = step;
    if (what === "feel") return this.#bear.feel(to);
    if (what === "look" || what === "go") return this.#do("cogent", step);
    const paw = this.#paw, element = this.#things[thing ?? this.state.hat];
    if (this.#alone && what === "move") {
      element.style.setProperty("--slide", `${0.8 * pace}s`);
      element.classList.add("carried");
      this.#do("cogent", step);
      if (!calm.matches) await new Promise((resolve) => setTimeout(resolve, 800 * pace));
      element.classList.remove("carried");
      return;
    }
    if (thing && ["move", "wear"].includes(what)) {
      await paw.reach(this.#bear, element, pace);
      const box = this.#world.getBoundingClientRect(), head = this.#bear.head();
      const goal = what === "wear" ? [(head.left + head.right) / 2, head.top] : [box.left + to[0] / 100 * box.width, box.top + to[1] / 100 * box.height];
      element.style.setProperty("--slide", `${0.8 * pace}s`);
      element.classList.add("carried");
      if (what === "wear") {
        const [x, y] = this.#point({ clientX: goal[0], clientY: goal[1] });
        element.style.left = `${x}%`; element.style.top = `${y}%`;
      } else this.#do("cogent", step);
      await paw.carry(goal, 0.8 * pace);
      element.classList.remove("carried");
      if (what === "wear" && this.#alone) this.#lay(thing); // The bear left meanwhile.
      else if (what === "wear") this.#do("cogent", step);
      return;
    }
    if (what === "write") return this.#rewrite(step, pace);
    const { at } = this.#offers[what];
    const control = at && ({ weather: `#weather [value=${to}]`, music: to === "off" ? "#player" : `#tunes [value=${to}]`, read: `#titles [value=${to}]` }[what] ?? `#${at}`);
    const target = control ? document.querySelector(control) : element;
    if (["titles", "reading", "notes"].includes(at)) await this.#reveal(target);
    const { top, bottom } = target?.getBoundingClientRect() ?? {};
    // What is off the screen changes without the paw.
    if (!this.#alone && target && bottom > 0 && top < innerHeight) { await paw.reach(this.#bear, target, pace); await paw.press(); }
    if (what !== "sky") return this.#do("cogent", step);
    const from = this.state.hour, frames = calm.matches ? 1 : 45;
    for (let i = 1; i <= frames; i++) {
      this.state.hour = from + (to - from) * i / frames;
      this.#sky();
      await new Promise(requestAnimationFrame);
    }
    this.#do("cogent", step);
  }

  /** Scrolls to where something happens that would not be seen otherwise. */
  async #reveal(target) {
    const { top, bottom } = target.getBoundingClientRect();
    const notes = target.id === "notes"; // Farther down, the bear and its words would cover them.
    if (notes ? top >= 0 && top < innerHeight * 0.3 : bottom > 80 && top < innerHeight - 80) return;
    (notes ? target : $("reading")).scrollIntoView({ behavior: calm.matches ? "auto" : "smooth", block: "start" });
    if (!calm.matches) await new Promise((resolve) => setTimeout(resolve, 700));
  }
  async #rewrite(step, pace) {
    const sign = [...this.#shown.values()].find((each) => each.dataset.words === step.thing);
    const target = sign ?? (step.thing.endsWith("title") ? document.querySelector(`#titles [value=${this.state.text}]`) : $("text"));
    if (sign && sign.closest("#world")) this.#world.scrollIntoView({ behavior: calm.matches ? "auto" : "smooth", block: "center" });
    else await this.#reveal(target);
    if (!this.#alone) { await this.#paw.reach(this.#bear, target, pace); await this.#paw.press(); }
    this.#do("cogent", step);
    if (!calm.matches) target.animate([{ opacity: 0.2 }, { opacity: 1 }], 500);
  }

  /** What the Cogent keeps, for other browsers. What the person pasted stays in this one,
   *  and so does what was made of it. */
  copy(at) {
    const { notes, words } = this.#written(false);
    const made = (words) => JSON.stringify({ ...this.state, at, own: "", marks: [], text: "bees", notes, words, secret: [] });
    return bytes(made(words)) > MOST.copy ? made({}) : made(words);
  }

  /** A copy from another browser, with what only this one has. */
  joined(copy) {
    const { own, secret } = this.state, { notes, words } = this.#written(true), list = (v) => Array.isArray(v) ? v : [];
    const theirs = Object.keys(copy.words ?? {});
    return { ...copy, own, secret: secret.filter((each) => !theirs.includes(each)), notes: [...notes, ...list(copy.notes)], words: { ...words, ...copy.words } };
  }

  /** Where things are on the live page. */
  snapshot() {
    return this.#geometry.snapshot([...this.#shown]);
  }

  /** What the Cogent gets to know about the page with every question. Without `own` it
   *  does not get the text that the person pasted, nor what was made of it. The texts come last, because the Cogent
   *  reads only the beginning of a very long page. It gets them all, so that it can open
   *  one and mark something in it in the same answer. */
  describe(more = "", own = true) {
    const { state } = this, { notes, words } = own ? state : this.#written(false);
    const text = this.#paragraphs(state.text, words).join("\n\n"), marks = state.marks.filter((mark) => own || text.includes(mark));
    const mine = state.text === "own", hidden = mine && !own, now = Date.now(), ago = (at) => `${Math.round((now - at) / 1000)} s ago`;
    const count = this.#paragraphs().length, done = Object.keys(words).filter((spot) => spot.startsWith(`${state.text} `) && /\d$/.test(spot)).map((spot) => +spot.split(" ")[1]).filter((n) => n <= count).sort((a, b) => a - b);
    const long = count > 3 ? `, ${count} paragraphs, ${done.length ? `of which ${done.join(", ")} are rewritten` : "none of them rewritten yet"}. To rewrite or translate it all, write at most three of them in one answer, and while some are left, say that there is more and ask whether to go on` : "";
    const parts = [
      `You are in ${state.place === "den" ? this.#yours ? "your den, the warm room you got when you were adopted" : "a den, a warm room" : "a field, a small toy world on Softmax's page"}. ${PLACES} X above 75 with Y above 45 is behind you and your words.${this.#yours ? "" : " This page is about another Cogent, which is away while you are here."}`,
      `Live DOM (name role left top right bottom in world X Y):\n${this.snapshot()}`,
      `Placement skill: check the Live DOM, then use place, not a guessed move. "on" rests a thing on its target or hangs a photo from the string (one line each), "beside" puts it right of it. Never claim a missed step.`,
      `Things:\n${this.#thingsNow}`,
      `The sky shows ${$("clock").textContent}, ${dayPart(state.hour)}. Weather: ${state.weather}. Lamp: ${state.lamp ? "on" : "off"}. Record player: ${state.tune}.`,
      `Signs on the page: ${[...this.#shown].map(([name, sign]) => `${name} “${words[sign.dataset.words] ?? this.#signs.get(sign)}”`).join(", ")}.${Object.keys(state.words).length ? " Some words on the page are rewritten." : ""}`,
      marks.length && !hidden ? `Marked in it: ${marks.map((m) => `“${m}”`).join(", ")}` : "",
      notes.length ? `${this.#yours ? "Your notes" : "Notes on the page"}: ${notes.map((n) => `“${n}”`).join(", ")}` : "",
      !this.#yours ? "" : this.home ? `The person adopted you${state.name ? ` and calls you ${state.name}` : ""}.`
        : `The adoption papers below say: name ${state.name || "still empty"}. Only the person can sign them.`,
      state.deeds.length && this.#yours ? `You did together: ${state.deeds.join(", ")}.` : "",
      more,
      this.#log.length ? `Lately: ${this.#log.map(({ at, text, quoted }) => `${text}${own ? quoted : ""} (${ago(at)})`).join("; ")}.` : "The person has not touched anything yet.",
      MANNERS,
      `Actions you can write:\n${this.#actions}`,
      `Text that is open: ${mine ? `the person's own${!state.own ? ", still empty" : hidden ? ", which you read once they talk to you" : `, without a title${long}`}` : `“${this.#title(state.text, words)}”`}`,
    ].filter(Boolean);
    // The Cogent reads 12 KiB of all this.
    if (!hidden) parts[parts.length - 1] += `\n${this.#told(words, Math.max(2000, MOST.told - bytes(parts.join("\n\n"))))}`;
    parts.push(...Object.entries(TEXTS).filter(([id]) => id !== state.text).map(([id]) => `Text that is not open, to open it write: read ${id}. “${this.#title(id, words)}”\n${this.#paragraphs(id, words).join("\n\n")}`));
    return parts.join("\n\n");
  }
}

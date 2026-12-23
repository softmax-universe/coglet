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

export const FEELINGS = ["happy", "laughing", "love", "surprised", "sad", "sleepy", "confused", "wink", "starstruck",
  "shy", "dizzy", "scared", "singing", "yes", "no", "hello", "wiggle", "bop", "yawn", "sneeze"];
const THINGS = { ...TOYS, ...PICTURES };
const START = {
  place: "field", hour: 18.7, weather: "clear", lamp: false, tune: "off", hat: null,
  things: Object.fromEntries(Object.entries(THINGS).map(([id, { at }]) => [id, at])),
  text: "bees", own: "", marks: [], notes: [], name: "", deeds: [],
};
const MOST = { notes: 4, marks: 8, deeds: 6, note: 280, own: 6000, log: 8 };
export const NAME = /^[\p{L}\p{N}][\p{L}\p{N} '’-]{0,23}$/u;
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
  state.own = text(s.own, MOST.own) ?? "";
  if (Object.hasOwn(TEXTS, s.text ?? "") || (s.text === "own" && state.own)) state.text = s.text;
  if (NAME.test(s.name ?? "")) state.name = s.name;
  for (const [list, most] of [["marks", MOST.note], ["notes", MOST.note], ["deeds", 60]]) {
    if (Array.isArray(s[list])) state[list] = s[list].map((v) => text(v, most)).filter(Boolean).slice(0, MOST[list]);
  }
  return state;
}

/** Fires `did` with `{who, what, thing}` for whatever happens, `who` being "you" or
 *  "cogent", and `change` when there is something to save. */
export class World extends EventTarget {
  state = sound();
  home = false; // whether the Cogent has been adopted
  #world = $("world"); #things = {}; #log = []; #weather; #paw = new Paw(); #turn = Promise.resolve();
  #bear;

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
    this.#controls();
    this.#reading();
    this.load();
  }

  /** Show `saved`, or the world as it is in the beginning. */
  load(saved) {
    play("off");
    this.state = sound(saved);
    if (this.home) this.state.place = saved?.place === "field" ? "field" : "den";
    this.#show();
    this.#tune(false);
  }

  // ------------------------------------------------------------------ what it looks like

  #place(id, { about, art, size = 8.6, caption, tilt }) {
    const element = document.createElement("button");
    element.type = "button";
    element.className = caption ? "thing picture" : "thing";
    element.dataset.thing = id;
    element.setAttribute("aria-label", `${about.replaceAll("you", "the Cogent")}. Move it with the arrow keys.`);
    element.style.setProperty("--size", size);
    element.innerHTML = caption
      ? `<span class="photo" style="--tilt: ${tilt}deg"><svg viewBox="0 0 120 100" aria-hidden="true">${art}</svg><canvas width="180" height="180"></canvas><b>${caption}</b></span>` : art;
    $("things").append(this.#things[id] = element);
    let grip;
    element.addEventListener("pointerdown", (event) => {
      if (event.button) return;
      element.setPointerCapture(event.pointerId);
      const [x, y] = this.#point(event), [ax, ay] = this.#at(id);
      grip = { dx: ax - x, dy: ay - y, moved: false };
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
      const { moved } = grip;
      grip = undefined;
      element.classList.remove("held");
      $("box").classList.remove("over");
      if (event.type === "pointercancel") return;
      if (!moved) return this.#do("you", { what: "hop", thing: id });
      this.#do("you", this.#onBear(event) ? { what: "wear", thing: id } : { what: "move", thing: id });
    };
    element.addEventListener("pointerup", drop);
    element.addEventListener("pointercancel", drop);
    element.addEventListener("click", (event) => { if (!event.detail) this.#do("you", { what: "hop", thing: id }); });
    element.addEventListener("keydown", (event) => {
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

  /** Things farther back are smaller, and those above the ground float. */
  #lay(id) {
    const [x, y] = this.state.things[id], element = this.#things[id];
    element.style.left = `${x}%`;
    element.style.top = `${y}%`;
    const picture = Object.hasOwn(PICTURES, id);
    element.style.setProperty("--depth", picture || y < 60 ? 1 : 0.72 + (y - 60) / 36 * 0.5);
    element.style.zIndex = Math.round(y);
    element.classList.toggle("floats", y < 60);
  }

  #wear(id) {
    const before = this.state.hat;
    this.state.hat = id;
    document.body.classList.toggle("hatted", Boolean(id));
    for (const each of [before, id]) {
      if (!each) continue;
      const element = this.#things[each], worn = each === id;
      element.classList.toggle("worn", worn);
      if (worn) $("hat").append(element); else { $("things").append(element); this.#lay(each); }
    }
  }

  #show() {
    const { state } = this, world = this.#world;
    world.dataset.place = state.place;
    document.body.classList.toggle("home", this.home);
    $("land").innerHTML = state.place === "den" ? DEN : FIELD;
    $("lamp").innerHTML = state.place === "den" ? FLOOR_LAMP : LAMP;
    for (const id of Object.keys(THINGS)) this.#lay(id);
    this.#wear(state.hat);
    this.#sky(); this.#air(); this.#light();
    this.#read(); this.#notes(); this.papers();
  }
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
    $("own").addEventListener("input", () => {
      this.state.own = $("own").value.slice(0, MOST.own);
      this.state.marks = [];
      this.dispatchEvent(new Event("change"));
    });
  }
  get #text() { return this.state.text === "own" ? this.state.own : TEXTS[this.state.text].text; }
  #read() {
    const { text, marks, own } = this.state;
    for (const each of $("titles").children) each.setAttribute("aria-pressed", each.value === text);
    $("own").hidden = text !== "own";
    if ($("own").value !== own) $("own").value = own;
    $("text").hidden = text === "own" && !marks.length;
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

  /** Carries out one step, whoever does it, and tells about it. */
  #do(who, { what, thing, to }) {
    const { state } = this, element = this.#things[thing], cap = (s) => s[0].toUpperCase() + s.slice(1);
    let told, deed;
    switch (what) {
      case "move":
        if (to) { if (state.hat === thing) this.#wear(null); state.things[thing] = to; this.#lay(thing); }
        told = `moved ${thing} to ${state.things[thing].map(Math.round).join(" ")}`;
        deed = state.things[thing][1] < 45 && Object.hasOwn(TOYS, thing) ? `Hung the ${thing} in the sky` : "Rearranged the world";
        break;
      case "hop":
        element.classList.remove("hops"); void element.offsetWidth; element.classList.add("hops");
        told = `made ${thing} hop`;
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
        told = state.text === "own" ? "marked a passage in the person's text" : `marked “${to.slice(0, 60)}”`;
        deed = state.text === "own" ? "Read something of yours" : `Read about ${{ bees: "dancing bees", octopus: "octopuses", voyager: "a record in space" }[state.text]}`;
        break;
      case "note":
        state.notes = [to, ...state.notes].slice(0, MOST.notes); this.#notes();
        told = "pinned a note";
        deed = "Took notes";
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
    if (deed) this.#deed(deed);
    this.#log.push({ at: Date.now(), text: `${who === "you" ? "the person" : "you"} ${told}` });
    this.#log.splice(0, this.#log.length - MOST.log);
    this.dispatchEvent(new CustomEvent("did", { detail: { who, what, thing, to, told: cap(told) } }));
    this.dispatchEvent(new Event("change"));
  }

  // -------------------------------------------------------------- what the Cogent can do

  /** Every action: how the Cogent is told to write it, and what makes a step of its
   *  words, or nothing if they make no sense. `at` is where its paw goes. */
  #offers = {
    move: { how: "move THING X Y", step: ([thing, x, y]) => this.#isThing(thing) && x !== undefined && Number.isFinite(+x) && Number.isFinite(+(y ?? NaN))
      && { what: "move", thing, to: [within(+x, 2, 98), within(+y, 6, 96)] } },
    hop: { how: "hop THING", step: ([thing]) => this.#isThing(thing) && { what: "hop", thing } },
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
    note: { how: "note WORDS (pins a note of yours next to the text, for summaries; at most 280 characters)", at: "notes", step: (_, rest) => rest && { what: "note", to: rest.slice(0, MOST.note).toWellFormed() } },
    name: { how: "name NAME (writes your name on the papers; only one that the person chose)", at: "name", step: (_, rest) => !this.home && NAME.test(rest) && { what: "name", to: rest } },
    look: { how: "look world | look text | look papers | look homes (scrolls there)", step: ([to]) => (["world", "text"].includes(to) || to === (this.home ? "homes" : "papers")) && { what: "look", to } },
    go: { how: "go den | go field", step: ([to]) => this.home && ["den", "field"].includes(to) && { what: "go", to } },
    feel: { how: `feel ${FEELINGS.join("|")} (your face)`, step: ([to]) => FEELINGS.includes(to) && { what: "feel", to } },
  };
  #isThing(id) { return Object.hasOwn(THINGS, id ?? ""); }

  /** One line of the Cogent as a step, or undefined. */
  #parse(line) {
    const [, word, rest] = /^([a-z]+)\s*(.*)$/s.exec(line.trim()) ?? [];
    if (!Object.hasOwn(this.#offers, word ?? "")) return undefined;
    return this.#offers[word].step(rest.toLowerCase().split(/\s+/).filter(Boolean), rest.trim()) || undefined;
  }

  /** Carries out what the Cogent wrote, one step after the other, with its paw. Each line
   *  is read when its turn comes, as it may be about what the one before it changed.
   *  Resolves to how many lines made sense. */
  act(lines) {
    const pace = lines.length > 5 ? 0.5 : lines.length > 2 ? 0.75 : 1;
    const all = this.#turn.then(async () => {
      let made = 0;
      for (const line of lines) {
        const step = this.#parse(line);
        if (!step) continue;
        made += 1;
        await this.#perform(step, pace).catch((error) => console.warn("the Cogent's step failed:", error));
      }
      await this.#paw.rest();
      return made;
    });
    this.#turn = all.catch(() => {});
    return all;
  }
  async #perform(step, pace) {
    const { what, thing, to } = step;
    if (what === "feel") return this.#bear.feel(to);
    if (what === "look" || what === "go") return this.#do("cogent", step);
    const paw = this.#paw, element = this.#things[thing ?? this.state.hat];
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
      if (what === "wear") this.#do("cogent", step);
      return;
    }
    const { at } = this.#offers[what];
    const control = at && ({ weather: `#weather [value=${to}]`, music: to === "off" ? "#player" : `#tunes [value=${to}]`, read: `#titles [value=${to}]` }[what] ?? `#${at}`);
    const target = control ? document.querySelector(control) : element;
    const { top, bottom } = target?.getBoundingClientRect() ?? {};
    // What is off the screen changes without the paw.
    if (target && bottom > 0 && top < innerHeight) { await paw.reach(this.#bear, target, pace); await paw.press(); }
    if (what !== "sky") return this.#do("cogent", step);
    const from = this.state.hour, frames = calm.matches ? 1 : 45;
    for (let i = 1; i <= frames; i++) {
      this.state.hour = from + (to - from) * i / frames;
      this.#sky();
      await new Promise(requestAnimationFrame);
    }
    this.#do("cogent", step);
  }

  /** What the Cogent gets to know about the page with every question. Without `own` it
   *  does not get the text that the person pasted. The texts come last, because the Cogent
   *  reads only the beginning of a very long page. It gets them all, so that it can open
   *  one and mark something in it in the same answer. */
  describe(more = "", own = true) {
    const { state } = this, mine = state.text === "own", hidden = mine && !own, now = Date.now(), ago = (at) => `${Math.round((now - at) / 1000)} s ago`;
    const things = Object.entries(THINGS).map(([id, { about }]) =>
      `- ${id}: ${about}, ${state.hat === id ? "on your head" : `at ${state.things[id].map(Math.round).join(" ")}`}`);
    const parts = [
      `You are in ${state.place === "den" ? "your den, the warm room you got when you were adopted" : "a field, a small toy world on Softmax's page"}. Positions are X Y: X from 0 left to 100 right, Y from 0 at the top of the sky to 100 in front. The ground begins at Y 60, and things above it float. X above 80 with Y above 60 is behind you.`,
      `Things:\n${things.join("\n")}`,
      `The sky shows ${$("clock").textContent}, ${dayPart(state.hour)}. Weather: ${state.weather}. Lamp: ${state.lamp ? "on" : "off"}. Record player: ${state.tune}.`,
      state.marks.length && !hidden ? `Marked in it: ${state.marks.map((m) => `“${m}”`).join(", ")}` : "",
      state.notes.length ? `Your notes: ${state.notes.map((n) => `“${n}”`).join(", ")}` : "",
      this.home ? `The person adopted you${state.name ? ` and calls you ${state.name}` : ""}.`
        : `The adoption papers below say: name ${state.name || "still empty"}. Only the person can sign them.`,
      state.deeds.length ? `You did together: ${state.deeds.join(", ")}.` : "",
      more,
      this.#log.length ? `Lately: ${this.#log.map(({ at, text }) => `${text} (${ago(at)})`).join("; ")}.` : "The person has not touched anything yet.",
      `Actions you can write:\n${Object.entries(this.#offers).filter(([word]) => word !== (this.home ? "name" : "go")).map(([, { how }]) => `- ${how}`).join("\n")}`,
      `Text that is open: ${mine ? `the person's own${!state.own ? ", still empty" : hidden ? ", which you read once they talk to you" : ""}` : `“${TEXTS[state.text].title}”`}${hidden ? "" : `\n${this.#text}`}`,
      ...Object.entries(TEXTS).filter(([id]) => id !== state.text).map(([id, { title, text }]) => `Text that is not open, to open it write: read ${id}. “${title}”\n${text}`),
    ];
    return parts.filter(Boolean).join("\n\n");
  }
}

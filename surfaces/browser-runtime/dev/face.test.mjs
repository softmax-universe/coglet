// Babybear's face after a failed answer, and without Cogora's voice, without a browser or a Cogora:
//
//   node --test dev/face.test.mjs
//
// The element (web/js/babybear.js) and its poses (web/js/babybear/pose.js) are the real
// ones, and so is what decides between voice and text (babybear/voice.js). The page, the clock
// and whatever draws, listens, speaks or connects are stand-ins.
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";

const from = (path) => new URL(path, import.meta.url);
const js = mkdtempSync(`${tmpdir()}/babybear-face-`);
after(() => rmSync(js, { recursive: true, force: true }));
cpSync(from("../web/js"), js, { recursive: true });
const stand = (file, code) => writeFileSync(`${js}/${file}`, code);
stand("package.json", '{"type":"module"}');
// As build.sh makes it.
stand("babybear/expressions.js", `export default ${readFileSync(from("../../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json"), "utf8")}`);
stand("babybear/face-stage.js", `export class FaceStage {
  select() {} pause() {} dispose() {}
  draw(_clock, _still, pose) { globalThis.drawn = pose; }
}`);
stand("babybear/turn.js", "export const takeTurn = () => () => {}, watchTurn = (tell) => { globalThis.turn = tell; };");
// What Cogora offers. A check changes it and then `tell`s the page.
globalThis.cogora = { speaks: true, hears: true };
const tell = () => globalThis.dispatchEvent(new Event("babybear-voice"));
stand("babybear/stream.js", `export const offer = async () => {}, ready = () => false, giveUp = () => {},
  streams = () => globalThis.cogora.hears === true, hears = () => globalThis.cogora.hears,
  talk = (...args) => globalThis.talkStream(...args);`);
stand("babybear/aloud.js", `export const follow = () => () => {}, offer = () => {}, warm = () => {},
  speaks = () => globalThis.cogora.speaks === true, voice = () => globalThis.cogora.speaks,
  held = () => Boolean(globalThis.cogora.held),
  utter = (on) => { globalThis.uttered = on; return { write: (text) => { globalThis.spoken.push(text); return true; }, stop: () => { globalThis.stopped = true; } }; };`);
stand("coglet-runtime.js", `export const check = () => {}, cogora = "http://cogora.invalid",
  emit = (kind, payload) => { globalThis.emitted?.push(JSON.parse(payload.text)); },
  watch = (tell) => { globalThis.runtime = tell; },
  leaveFace = () => { globalThis.left = (globalThis.left ?? 0) + 1; globalThis.faceSend?.({ type: "face-leave" }); },
  joinFace = (kind) => { globalThis.joined?.push(kind); globalThis.faceSend?.({ type: "face-join", kind }); },
  watchFace = (tell) => { globalThis.face = tell; globalThis.faceWatchers ??= new Set(); globalThis.faceWatchers.add(tell); return () => globalThis.faceWatchers.delete(tell); };`);
stand("softmax-app.js", "export const watchSoftmaxApp = (tell) => { globalThis.app = tell; };");

// The clock and the timers go on only when a check says so.
let now = 0, timers = [], frame;
performance.now = () => now;
globalThis.setTimeout = (run, wait = 0, ...args) => {
  const timer = { at: now + wait, run: () => run(...args) };
  timers.push(timer);
  return timer;
};
globalThis.clearTimeout = (timer) => { timers = timers.filter((other) => other !== timer); };
globalThis.requestAnimationFrame = (draw) => { frame = draw; };
globalThis.cancelAnimationFrame = () => {};
function pass(milliseconds) {
  now += milliseconds;
  const due = timers.filter((timer) => timer.at <= now);
  timers = timers.filter((timer) => timer.at > now);
  for (const timer of due) timer.run();
  frame?.();
}
/** Lets what waits for a promise go on. */
const settle = () => new Promise((resolve) => setImmediate(resolve));

/** As much of an element as Babybear uses. */
class Node extends EventTarget {
  attributes = new Map();
  dataset = {};
  style = { setProperty() {} };
  classList = { toggle() {} };
  textContent = "";
  value = "";
  clientWidth = 120;
  isConnected = true;
  get ariaPressed() { return this.getAttribute("aria-pressed"); }
  setAttribute(name, value) { this.attributes.set(name, String(value)); }
  toggleAttribute(name, force) { if (force) this.setAttribute(name, ""); else this.attributes.delete(name); this.attributeChangedCallback?.(); }
  getAttribute(name) { return this.attributes.get(name) ?? null; }
  hasAttribute(name) { return this.attributes.has(name); }
  getContext() { return {}; }
  focus() {}
  append() {}
  attachShadow() {
    const parts = new Map();
    this.shadowRoot = Object.assign(new EventTarget(), {
      append() {},
      querySelector: (selector) => parts.get(selector) ?? parts.set(selector, Object.assign(new Node(), { hidden: selector === "form" })).get(selector),
    });
    return this.shadowRoot;
  }
}
let Babybear;
const browsers = [];
let page = new EventTarget();
const observers = [];
Object.assign(globalThis, {
  HTMLElement: Node,
  document: Object.assign(new EventTarget(), { hidden: false, createElement: () => new Node() }),
  customElements: { define: (_, element) => { Babybear = element; } },
  matchMedia: () => Object.assign(new EventTarget(), { matches: false }),
  MutationObserver: class { constructor(tell) { this.tell = tell; } observe(node) { observers.push({ node, tell: this.tell }); } },
  ResizeObserver: class { observe() {} },
  IntersectionObserver: class { constructor(tell) { this.tell = tell; } observe() { queueMicrotask(() => this.tell([{ isIntersecting: true }])); } disconnect() {} },
  addEventListener: (...all) => page.addEventListener(...all),
  dispatchEvent: (event) => page.dispatchEvent(event),
  // The browser's own, which must not be used.
  speechSynthesis: { speak() { browsers.push("speak"); }, cancel() {} },
  SpeechSynthesisUtterance: class {},
  SpeechRecognition: class { static available = async () => { browsers.push("available"); return "available"; }; start() { browsers.push("listen"); } },
  webkitSpeechRecognition: class { start() { browsers.push("listen"); } },
  localStorage: { getItem: () => null, setItem() {} },
  devicePixelRatio: 1,
  fetch: async () => ({ ok: true, status: 200, json: async () => ({ coglet_id: "c1" }) }),
});
await import(pathToFileURL(`${js}/babybear.js`));

/** A bear on a page. With `running`, its coglet runs. */
async function bear({ running = true, cogora = {}, onDevice = false, early = true, tab = false } = {}) {
  timers = [];
  globalThis.cogora = { speaks: true, hears: true, ...cogora };
  browsers.length = 0;
  globalThis.spoken = [];
  page = new EventTarget(); // Earlier bears are gone.
  const element = new Babybear();
  if (!tab) element.setAttribute("always", "");
  if (early) element.setAttribute("early", ""); // It shows before its coglet runs.
  if (onDevice) element.setAttribute("on-device", "");
  element.connectedCallback();
  if (running) globalThis.runtime({ event: "connected", runtime: "r1", path: "/user/someone/runtimes/tab" });
  // Without a coglet, this is what lets it show: a try to connect that failed.
  else globalThis.runtime({ event: "disconnected" });
  await settle();
  const part = (selector) => element.shadowRoot.querySelector(selector);
  return {
    element,
    part,
    /** Whether the mouth is zipped, what the page says about the voice, and which buttons it has. */
    voice(zipped, notice, { mic = true, sound = true } = {}) {
      pass(0);
      assert.equal(Boolean(globalThis.drawn.zip), zipped, "zipped");
      assert.equal(part("#voice").textContent, notice);
      assert.equal(!part("#mic").hidden, mic, "the microphone button");
      assert.equal(!part("#sound").hidden, sound, "the speaker button");
    },
    async open() { await element.talk(); },
    looks: (name) => assert.equal(part("#bear").getAttribute("aria-label"), `Babybear, ${name}`),
    says: (text) => assert.equal(part("#bubble").textContent, text),
    /** What the coglet renders. */
    told(what) {
      element.textContent = JSON.stringify(what);
      observers.find((observer) => observer.node === element).tell();
    },
  };
}

/** `oops` shows once, and then the bear is idle, not thinking again. */
function recovers({ looks }) {
  looks("oops");
  pass(3000);
  looks("idle");
  pass(3000);
  looks("idle");
}

test("checked page actions finish before completion words, and failures replace them", async () => {
  const it = await bear();
  let finish;
  it.element.beforeAnswer = actions => {
    assert.deepEqual(actions, ['place star on player']);
    return new Promise(resolve => { finish = resolve; });
  };
  it.told({ say: 'Done.', do: ['place star on player'] });
  assert.notEqual(it.part('#bubble').textContent, 'Done.');
  finish('Placement could not be verified.');
  await settle();
  it.says('Placement could not be verified.');
});

test("standalone news never joins a checked answer or bypasses its completion gate", async () => {
  const it = await bear();
  let finish, checks = 0;
  it.element.beforeAnswer = () => {
    checks += 1;
    return new Promise(resolve => { finish = resolve; });
  };
  it.element.ask("tidy up");
  it.told({ news: "A new note arrived." });
  it.says("A new note arrived.");
  assert.equal(checks, 0, "news is not an action-bearing answer");
  it.told({ say: "Done.", do: ["place star on player"] });
  it.says("A new note arrived.");
  assert.equal(checks, 1);
  finish("Placement could not be verified.");
  await settle();
  it.says("Placement could not be verified.");
  assert.deepEqual(globalThis.spoken, ["Placement could not be verified."], "news never joins completion speech");
});

for (const replacement of [undefined, "Placement could not be verified."]) {
  test(`news received during checked actions stays separate from their ${replacement ? "failure" : "success"}`, async () => {
    const it = await bear();
    let finish, checks = 0;
    it.element.beforeAnswer = () => {
      checks += 1;
      return new Promise(resolve => { finish = resolve; });
    };
    it.element.ask("tidy up");
    it.told({ say: "Done.", do: ["place star on player"] });
    assert.ok(it.element.engaged);
    it.told({ news: "A new note arrived." });
    it.says("A new note arrived.");
    it.told({ news: "Another note arrived." });
    it.says("Another note arrived.");
    assert.equal(checks, 1, "news does not invoke or finish the action check");
    assert.ok(it.element.engaged);
    finish(replacement);
    await settle();
    it.says(replacement ?? "Done.");
    assert.ok(globalThis.spoken.includes(replacement ?? "Done."), "completion is spoken independently");
    assert.ok(globalThis.spoken.every(text => !text.includes("\n\n")), "no news is concatenated into speech");
    // Independently shown news is never buffered for this answer or a later one.
    it.element.beforeAnswer = undefined;
    it.element.ask("anything else?");
    it.told({ say: "Nothing else." });
    it.says("Nothing else.");
  });
}

/** A bear whose page is still busy with an answer's actions. `finish` ends that. */
async function checking() {
  const it = await bear(), held = [];
  it.element.beforeAnswer = () => new Promise((resolve) => held.push(resolve));
  it.element.ask("tidy up");
  it.told({ show: "thinking" });
  it.told({ say: "Old.", do: ["hop ball"] });
  assert.ok(it.element.engaged, "it is not done yet");
  return Object.assign(it, { held, async finish(at = 0) { held[at](); await settle(); } });
}
const escape = (it) => it.element.shadowRoot.dispatchEvent(Object.assign(new Event("keydown"), { key: "Escape" }));
for (const [name, interrupt] of [
  ["a new question", (it) => it.element.ask("something else")],
  ["Escape", escape],
  ["a lost connection", () => globalThis.runtime({ event: "disconnected" })],
  ["signing out", () => globalThis.runtime({ event: "signed-out" })],
  ["a terminal connection failure", () => globalThis.runtime({ event: "failed" })],
  ["a failed step of the coglet", () => globalThis.runtime({ event: "fault", coglet: "c1" })],
  ["another face", (it) => { it.element.setAttribute("words", ""); it.element.attributeChangedCallback(); }],
]) {
  test(`after ${name} an answer that waited for its page is neither shown nor said`, async () => {
    const it = await checking();
    interrupt(it);
    await settle();
    const before = it.part("#bubble").textContent;
    globalThis.uttered = globalThis.stopped = undefined;
    await it.finish();
    it.says(before);
    assert.deepEqual([globalThis.uttered, globalThis.stopped], [undefined, undefined]);
  });
}

test("an old completion does not stop the speech of a newer answer", async () => {
  const it = await checking();
  it.element.ask("something else");
  it.told({ say: "New.", do: [] });
  await it.finish(1);
  it.says("New.");
  globalThis.uttered.heard(true);
  globalThis.stopped = undefined;
  await it.finish(0);
  it.says("New.");
  it.looks("speaking");
  assert.equal(globalThis.stopped, undefined);
});

test("a tab's bear joins as web, shows while it wins, and goes while another face does", async () => {
  globalThis.joined = [];
  timers = [];
  globalThis.cogora = { speaks: true, hears: true };
  page = new EventTarget();
  const element = new Babybear();
  element.setAttribute("early", "");
  let turns = 0;
  element.addEventListener("cogent-turn", () => { turns += 1; });
  element.connectedCallback();
  assert.deepEqual(globalThis.joined, ["web"]);
  globalThis.face({ active: false, theirs: undefined, winner_kind: null });
  globalThis.app(null); // No app, and no window of the extension.
  globalThis.turn(false);
  globalThis.runtime({ event: "connected", runtime: "r1", path: "/user/someone/runtimes/tab" });
  await settle();
  assert.equal(element.theirs, undefined);
  assert.ok(element.hidden, "nothing shows before it is known");
  for (const [state, theirs] of [
    [{ active: true, theirs: false, winner_kind: "web" }, false],
    [{ active: false, theirs: true, winner_kind: "extension" }, true],
    // Signed out, refused and an older Cogora all say this.
    [{ active: false, theirs: false, winner_kind: null }, false],
  ]) {
    const before = turns;
    globalThis.face(state);
    await settle();
    assert.equal(element.theirs, theirs);
    assert.equal(element.hidden, theirs);
    assert.equal(turns, before + 1);
  }
  element.isConnected = false;
  element.disconnectedCallback();
  await settle();
  delete globalThis.joined;
});

test("a tab notifies winner, no-winner and same-winner transitions exactly once", async (t) => {
  const it = await bear({ tab: true });
  t.after(async () => {
    it.element.isConnected = false; it.element.disconnectedCallback();
    await settle();
  });
  globalThis.app(false, false); globalThis.turn(false);
  globalThis.face({ theirs: undefined });
  await settle();
  const turns = [];
  it.element.addEventListener("cogent-turn", () => { turns.push(it.element.theirs); });
  for (const [index, theirs] of [false, undefined, false].entries()) {
    globalThis.face({ theirs });
    assert.equal(it.element.theirs, theirs);
    assert.equal(turns.length, index + 1, "each change is announced synchronously");
    globalThis.face({ theirs }); // An unchanged snapshot is not a turn.
    await settle();
    assert.equal(turns.length, index + 1, "unchanged snapshots and settling do not notify twice");
  }
  assert.deepEqual(turns, [false, undefined, false]);
});

test("a bear that is always there joins nothing", async () => {
  globalThis.joined = [];
  await bear();
  assert.deepEqual(globalThis.joined, []);
  delete globalThis.joined;
});

test("the coglet says what went wrong", async () => {
  const it = await bear();
  it.element.ask("three");
  it.told({ show: "thinking" });
  it.looks("thinking");
  it.told({ trouble: "My model did not accept the key." });
  it.says("My model did not accept the key.");
  recovers(it);
});

test("no answer comes in time", async () => {
  const it = await bear();
  it.element.ask("hello");
  it.told({ show: "thinking" });
  pass(60_000);
  it.says("I got no answer. Please ask me again.");
  recovers(it);
});

test("the coglet faults before it answers", async () => {
  const it = await bear();
  it.element.ask("hello");
  it.told({ show: "thinking" });
  globalThis.runtime({ event: "fault", coglet: "c1" });
  it.says("I lost my train of thought. Please ask me again.");
  recovers(it);
});

test("after a failed step the coglet starts again, and the bear stays", async (t) => {
  const real = globalThis.fetch;
  t.after(() => { globalThis.fetch = real; });
  let launches = 0, stops = 0;
  globalThis.fetch = (url, how) => { if (how.method === "POST") launches += 1; else stops += 1; return real(url, how); };
  const it = await bear({ early: false });
  const fail = async () => {
    globalThis.runtime({ event: "fault", coglet: "c1" });
    await settle();
  };
  /** The next start comes after `wait` milliseconds, and not sooner. */
  const startsAfter = async (wait) => {
    const before = launches;
    pass(wait - 1);
    await settle();
    assert.equal(launches, before, "not yet");
    pass(1);
    await settle();
    assert.equal(launches, before + 1, "started again");
  };
  const stays = () => {
    assert.equal(it.element.hidden, false, "the bear stays");
    it.says("I lost my train of thought. Please ask me again.");
  };

  it.element.ask("hello");
  await fail();
  stays();
  assert.equal(stops, 1, "Cogora is told to stop the old one");
  await startsAfter(2000);
  stays();
  // It fails again before it has answered anything, so the wait grows.
  it.element.ask("hello?");
  await fail();
  await startsAfter(4000);
  stays();
  it.element.ask("are you there?");
  it.told({ say: "Here I am." });
  it.says("Here I am.");
  await fail();
  await startsAfter(2000);
});

test("what is asked before the coglet is back is answered then", async () => {
  const it = await bear({ early: false });
  globalThis.runtime({ event: "fault", coglet: "c1" });
  await settle();
  it.element.ask("hello");
  assert.ok(it.element.waits);
  pass(2000);
  await settle();
  assert.ok(!it.element.waits, "it was asked");
  it.told({ say: "Here I am." });
  it.says("Here I am.");
});

test("no coglet comes to answer", async () => {
  const it = await bear({ running: false });
  it.element.ask("hello");
  it.looks("thinking");
  pass(60_000);
  it.says("I cannot reach my Cogent right now. Please ask me again in a moment.");
  recovers(it);
});

const NO_VOICE = "Voice is not available. You can type to me.";
const NO_SPEECH = "I cannot speak right now. You can type, and read my answers.";
const NO_HEARING = "Voice input is not available. You can type to me.";
const none = { mic: false, sound: false };

/** A typed question is answered, and nothing of the browser's voice or recognition is used. */
function typingWorks(it) {
  it.element.ask("hello");
  it.told({ say: "Here I am." });
  it.says("Here I am.");
  it.looks("idle");
  assert.deepEqual(browsers, []);
}

test("without Cogora's voice the mouth is zipped and the page says so, until it is back", async () => {
  const it = await bear({ cogora: { speaks: false, hears: false } });
  await it.open();
  it.voice(true, NO_VOICE, none);
  typingWorks(it);
  Object.assign(globalThis.cogora, { speaks: true, hears: true });
  tell();
  it.voice(false, "");
});

test("only the one that is missing is named, and the zip is for speaking", async () => {
  const mute = await bear({ cogora: { speaks: false } });
  await mute.open();
  mute.voice(true, NO_SPEECH, { sound: false });
  typingWorks(mute);
  const deaf = await bear({ cogora: { hears: false } });
  await deaf.open();
  deaf.voice(false, NO_HEARING, { mic: false });
  typingWorks(deaf);
});

test("nothing shows while it is being found out", async () => {
  const it = await bear({ cogora: { speaks: undefined, hears: undefined } });
  await it.open();
  it.voice(false, "", none);
});

test("sound that the browser holds back asks for a click, without a zip", async () => {
  const it = await bear();
  await it.open();
  globalThis.cogora.held = true;
  tell();
  it.voice(false, "Click the page to turn the sound on.");
  globalThis.cogora.held = false;
  tell();
  it.voice(false, "");
});

test("somebody who turned the sound off sees no zip", async () => {
  const it = await bear();
  await it.open();
  it.part("#sound").dispatchEvent(new Event("click"));
  globalThis.cogora.speaks = false;
  tell();
  it.voice(false, "", { sound: false });
});

test("a voice that fails in the middle of an answer stops, and the answer stays", async () => {
  const it = await bear();
  await it.open();
  it.element.ask("count");
  it.told({ say: "One. Two." });
  globalThis.uttered.heard(true);
  it.looks("speaking");
  globalThis.stopped = false;
  globalThis.cogora.speaks = false; // As aloud.js does when it fails.
  tell();
  globalThis.uttered.fails();
  assert.ok(globalThis.stopped, "the sound stops");
  it.says("One. Two.");
  it.looks("idle");
  it.voice(true, NO_SPEECH, { sound: false });
  typingWorks(it);
});

test("a bear for the device only does not listen, and sends nothing to Cogora", async () => {
  const it = await bear({ onDevice: true });
  await it.open();
  it.voice(false, NO_HEARING, { mic: false });
  assert.deepEqual(browsers, []);
});

// Pasted pictures. What decodes and encodes them is a stand-in: `encoded` says how many
// characters of base64 a canvas of some width gives.
let encoded = () => 100;
let pixels = { width: 800, height: 600 };
const drawn = [];
globalThis.createImageBitmap = async () => ({ ...pixels, close() {} });
globalThis.document.createElement = (name) => name !== "canvas" ? new Node() : ({
    getContext: () => ({ fillRect() {}, drawImage() {} }),
    toDataURL(type, quality) { drawn.push([this.width, this.height, quality]); return `data:${type};base64,${"A".repeat(encoded(this.width))}`; },
  });
const file = (type = "image/png", size = 1000) => ({ type, size, name: "shot.png" });

/** Pastes into the field, and returns whether the browser was kept from pasting by itself. */
async function paste(it, files, data = {}) {
  const event = new Event("paste", { cancelable: true });
  event.clipboardData = { files, getData: (type) => data[type] ?? "" };
  it.part("form").dispatchEvent(event);
  await settle();
  return event.defaultPrevented;
}
async function pasting(t) {
  [encoded, pixels, drawn.length] = [() => 100, { width: 800, height: 600 }, 0];
  globalThis.emitted = [];
  t.after(() => { globalThis.emitted = undefined; });
  const it = await bear();
  it.part("#picture canvas").getContext = () => ({ drawImage() {} });
  it.part("#picture").hidden = true; // As in its template.
  await it.open();
  it.shows = () => !it.part("#picture").hidden;
  it.send = async (text = "") => {
    it.part("input").value = text;
    it.part("form").dispatchEvent(new Event("submit", { cancelable: true }));
    await settle();
  };
  return it;
}

test("a pasted picture shows, can be removed, and goes before its question in pieces", async (t) => {
  const it = await pasting(t);
  encoded = () => 40_000;
  assert.ok(await paste(it, [file()]));
  assert.ok(it.shows());
  assert.ok(it.element.engaged);
  it.part("#remove").dispatchEvent(new Event("click"));
  assert.ok(!it.shows());
  await it.send("Without it");
  assert.deepEqual(globalThis.emitted.map((sent) => [sent.text, sent.image]), [["Without it", undefined]]);
  it.told({ say: "Fine." });
  it.says("Fine.");

  globalThis.emitted.length = 0;
  await paste(it, [file()]);
  await it.send("What is this?");
  assert.ok(!it.shows(), "it went");
  const question = globalThis.emitted.pop();
  assert.deepEqual([question.text, question.image], ["What is this?", { type: "image/jpeg" }]);
  assert.deepEqual(globalThis.emitted.map(({ image_part }) => [image_part.at, image_part.data.length]), [[0, 15_000], [1, 15_000], [2, 10_000]]);
  it.told({ say: "A cat.", saw: true });
  it.says("A cat.");

  globalThis.emitted.length = 0;
  await it.send("And now?");
  assert.equal(globalThis.emitted.length, 1, "a picture goes once");
});

test("a picture can go without words, also right after it was pasted", async (t) => {
  const it = await pasting(t);
  const event = new Event("paste", { cancelable: true });
  event.clipboardData = { files: [file("image/gif")], getData: () => "" };
  it.part("form").dispatchEvent(event);
  await it.send(); // It is still being made ready.
  assert.equal(globalThis.emitted.at(-1).text, "What is in this picture?");
  assert.equal(globalThis.emitted.length, 2);
});

test("a spoken question waits for picture preparation and takes it only once", async (t) => {
  const it = await pasting(t);
  const bitmap = globalThis.createImageBitmap;
  const navigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  t.after(() => {
    globalThis.createImageBitmap = bitmap;
    if (navigator) Object.defineProperty(globalThis, "navigator", navigator);
    else delete globalThis.navigator;
    delete globalThis.talkStream;
  });
  Object.defineProperty(globalThis, "navigator", { configurable: true,
    value: { permissions: { query: async () => ({ state: "granted" }) } } });
  let release, heard;
  globalThis.createImageBitmap = () => new Promise((resolve) => { release = () => resolve({ ...pixels, close() {} }); });
  globalThis.talkStream = (_, callbacks) => {
    heard = callbacks;
    return { began: Promise.resolve(), sound: true, end: async () => {}, cancel() {} };
  };
  await paste(it, [file()]);
  it.part("#mic").dispatchEvent(new Event("click"));
  await settle();
  heard.text("What is this?");
  heard.full();
  await settle();
  assert.equal(globalThis.emitted.length, 0, "words must not go without the pending picture");
  release();
  await settle();
  assert.equal(globalThis.emitted.length, 2);
  assert.ok(globalThis.emitted[0].image_part);
  assert.deepEqual([globalThis.emitted[1].text, globalThis.emitted[1].voice,
    globalThis.emitted[1].image], ["What is this?", true, { type: "image/jpeg" }]);
  assert.ok(!it.shows());
  globalThis.emitted.length = 0;
  await it.send("Next question");
  assert.deepEqual(globalThis.emitted.map(({ text, image }) => [text, image]), [["Next question", undefined]]);
});

test("an answer that did not see the picture is not taken for one that did", async (t) => {
  const it = await pasting(t);
  await paste(it, [file()]);
  await it.send("What is this?");
  const answers = [];
  it.element.addEventListener("cogent-answer", ({ detail }) => answers.push(detail));
  it.told({ say: "I guess.", do: ["hop"] });
  it.says("I cannot look at pictures yet, so I did not see yours.");
  assert.deepEqual(answers[0].do, []);
});

test("an answer after the wait ran out is still checked for the picture", async (t) => {
  const it = await pasting(t);
  await paste(it, [file()]);
  await it.send("What is this?");
  const answers = [];
  it.element.addEventListener("cogent-answer", ({ detail }) => answers.push(detail));
  pass(60_000);
  it.says("I got no answer. Please ask me again.");
  it.told({ say: "I guess.", do: ["hop"] });
  it.says("I cannot look at pictures yet, so I did not see yours.");
  assert.deepEqual([answers.at(-1).say, answers.at(-1).do], [undefined, []]);

  // It was answered, so what comes after, as for a task in Chrome, is not about it.
  it.told({ say: "The task is done." });
  it.says("The task is done.");

  await paste(it, [file()]);
  await it.send("And this?");
  pass(60_000);
  await it.send("Without one");
  it.told({ say: "Fine.", do: ["hop"] });
  it.says("Fine.");
  assert.deepEqual(answers.at(-1).do, ["hop"]);
});

test("a late form answer leaves the picture question and its timeout pending", async (t) => {
  const it = await pasting(t);
  await paste(it, [file()]);
  await it.send("What is this?");
  const answers = [];
  it.element.addEventListener("cogent-answer", ({ detail }) => answers.push(detail));
  // Animation frames are now bounded timers; only answer timers retain their identity.
  const pending = timers.filter(timer => timer.at - now > 500);
  assert.ok(pending.length > 0, "an answer timeout is pending");
  it.told({ say: "The earlier form was saved.", late: true });
  it.says("The earlier form was saved.");
  for (const timer of pending) assert.ok(timers.includes(timer), "pending timers remain");
  it.told({ say: "I guess.", do: ["hop"] });
  it.says("I cannot look at pictures yet, so I did not see yours.");
  assert.deepEqual(answers.at(-1).do, []);
  assert.equal(answers.at(-1).say, undefined);

  await paste(it, [file()]);
  await it.send("And this?");
  pass(30_000);
  it.told({ say: "Another earlier form was saved.", late: true });
  pass(30_000);
  it.says("I got no answer. Please ask me again.");
});

test("text is pasted as ever", async (t) => {
  const it = await pasting(t);
  assert.ok(!await paste(it, [], { "text/plain": "words" }));
  assert.ok(!await paste(it, [file()], { "text/plain": "a\tb", "text/html": "<table>" }), "cells of a table");
  assert.ok(!it.shows());
  assert.ok(!await paste(it, [file()], { "text/plain": "see this" }), "both");
  assert.ok(it.shows());
  assert.ok(await paste(it, [file()], { "text/plain": "shot.png" }), "a copied file, not its name");
});

test("a picture of another kind, or too large, is refused with words", async (t) => {
  const it = await pasting(t);
  const kinds = "I can only look at PNG, JPEG, WebP and GIF pictures.";
  const large = "That picture is too large for me. Please paste a smaller one, or a part of it.";
  await paste(it, [file("image/svg+xml")]);
  it.says(kinds);
  await paste(it, [file("image/png", 21 * 1024 * 1024)]);
  it.says(large);
  pixels = { width: 10_000, height: 10_000 };
  await paste(it, [file()]);
  it.says(large);
  pixels = { width: 4000, height: 3000 };
  encoded = () => 200_000;
  drawn.length = 0;
  await paste(it, [file()]);
  it.says(large);
  assert.equal(drawn.length, 15);
  assert.ok(!it.shows());
  // It is made smaller until it fits.
  encoded = (width) => (width > 1280 ? 200_000 : 100);
  drawn.length = 0;
  await paste(it, [file()]);
  assert.ok(it.shows());
  assert.deepEqual(drawn.at(-1), [1280, 960, 0.85]);
});

// Run Connect's real face callback against the real element and voice implementation.
const connect = readFileSync(from("../web/connect.html"), "utf8");
const faceCallback = connect.match(/watchFace\(\(\{ theirs \}\) => \{([\s\S]*?)\n    \}\);/)[1];
function connectState(it, theirs) {
  let words = false;
  const apply = new Function("bear", "theirs", "only", `let elsewhere; ${faceCallback}`);
  apply(it.element, theirs, () => { words = true; });
  assert.ok(words, "Connect updates its words gate too");
}

test("Connect's no-winner handoff stops playback, capture, drawing and new talk keys", async (t) => {
  const navigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  t.after(() => {
    if (navigator) Object.defineProperty(globalThis, "navigator", navigator);
    else delete globalThis.navigator;
    delete globalThis.talkStream;
  });
  Object.defineProperty(globalThis, "navigator", { configurable: true,
    value: { permissions: { query: async () => ({ state: "granted" }) } } });
  let captures = 0, cancelled = 0;
  globalThis.talkStream = () => {
    captures++;
    return { began: Promise.resolve(), sound: true, end: async () => {}, cancel() { cancelled++; } };
  };
  const it = await bear();
  connectState(it, false);
  it.told({ say: "Still speaking." });
  globalThis.uttered.heard(true);
  globalThis.stopped = false;
  connectState(it, undefined);
  assert.equal(globalThis.stopped, true, "playback stops immediately");
  const pose = globalThis.drawn;
  pass(500);
  assert.equal(globalThis.drawn, pose, "no more drawing");
  it.part("#mic").dispatchEvent(new Event("click"));
  globalThis.dispatchEvent(Object.assign(new Event("keydown"), { key: "Alt" }));
  pass(500);
  await settle();
  assert.equal(captures, 0, "neither a click nor Option starts capture while suspended");
  connectState(it, false);
  it.part("#mic").dispatchEvent(new Event("click"));
  await settle();
  assert.equal(captures, 1);
  connectState(it, undefined);
  assert.equal(cancelled, 1, "active capture stops immediately");
  globalThis.uttered = undefined;
  it.told({ say: "Late answer." });
  it.told({ news: "Late news." });
  assert.equal(globalThis.uttered, undefined, "late output cannot resume playback");
});

for (const theirs of [true, undefined]) {
  test(`a tab stays silent after arbitration becomes ${theirs}, including late output`, async (t) => {
    const navigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
    t.after(() => {
      if (navigator) Object.defineProperty(globalThis, "navigator", navigator);
      else delete globalThis.navigator;
      delete globalThis.talkStream;
    });
    Object.defineProperty(globalThis, "navigator", { configurable: true,
      value: { permissions: { query: async () => ({ state: "granted" }) } } });
    let captures = 0, cancelled = 0;
    globalThis.talkStream = () => {
      captures++;
      return { began: Promise.resolve(), sound: true, end: async () => {}, cancel() { cancelled++; } };
    };
    const it = await bear({ tab: true });
    t.after(() => { it.element.isConnected = false; it.element.disconnectedCallback(); });
    globalThis.app(false, false); globalThis.turn(false); globalThis.face({ theirs: false });
    await settle();
    it.told({ say: "Speaking as the winner." });
    globalThis.uttered.heard(true);
    globalThis.stopped = false;
    globalThis.face({ theirs });
    assert.equal(globalThis.stopped, true, "loss stops playback synchronously");
    assert.equal(it.element.hidden, true);
    globalThis.uttered = undefined;
    // Arrives after the old coglet has stopped, not just during the callback.
    await settle();
    it.told({ say: "Late answer." }); it.told({ news: "Late news." });
    assert.equal(globalThis.uttered, undefined, "late output stays silent");
    it.part("#mic").dispatchEvent(new Event("click"));
    globalThis.dispatchEvent(Object.assign(new Event("keydown"), { key: "Alt" }));
    pass(500); await settle();
    assert.equal(captures, 0, "loss gates new capture too");
    globalThis.face({ theirs: false }); await settle();
    it.part("#mic").dispatchEvent(new Event("click")); await settle();
    assert.equal(captures, 1, "winning permits capture again");
    globalThis.face({ theirs });
    assert.equal(cancelled, 1, "loss stops active capture synchronously");
    globalThis.face({ theirs: false }); await settle();
    it.told({ say: "Winning again." });
    assert.ok(globalThis.uttered, "winning permits playback again");
  });
}

for (const tab of [true, false]) {
  test(`arbitration never opens the ${tab ? "tab" : "always"} bear's text form`, async () => {
    const it = await bear({ tab, early: false });
    assert.equal(it.part("form").hidden, true, "unknown startup keeps the form closed");
    if (tab) {
      globalThis.app(false, false); globalThis.turn(false); globalThis.face({ theirs: false });
    } else it.element.toggleAttribute("arbitration-suspended", true);
    await settle();
    assert.equal(it.part("form").hidden, true);
    if (tab) {
      globalThis.face({ theirs: true }); globalThis.face({ theirs: false });
    } else it.element.toggleAttribute("arbitration-suspended", false);
    await settle();
    assert.equal(it.part("form").hidden, true, "resume keeps the form closed");
    it.part("#bear").dispatchEvent(new Event("click"));
    assert.equal(it.part("form").hidden, false, "the first click opens it");
    it.element.isConnected = false; it.element.disconnectedCallback();
    await settle();
  });
}

test("moving a running tab preserves its coglet and outstanding question; removal tears down", async (t) => {
  const fetch = globalThis.fetch, requests = [];
  globalThis.fetch = async (...args) => { requests.push(args); return fetch(...args); };
  t.after(() => { globalThis.fetch = fetch; });
  const it = await bear({ tab: true });
  globalThis.app(false, false); globalThis.turn(false); globalThis.face({ theirs: false });
  await settle();
  assert.equal(requests.filter(([, options]) => options.method === "POST").length, 1);
  it.element.ask("keep my place");
  assert.ok(it.element.engaged);
  const pending = timers.filter(timer => timer.at === now + 60_000);
  assert.equal(pending.length, 1, "the question has its patience timeout");
  t.after(async () => { it.element.isConnected = false; it.element.disconnectedCallback(); await settle(); });
  it.element.isConnected = false; it.element.disconnectedCallback();
  assert.equal(requests.length, 1, "disconnect quiesces without deleting the coglet");
  assert.ok(it.element.engaged, "the question remains outstanding while detached");
  it.element.isConnected = true; it.element.connectedCallback();
  await settle();
  assert.equal(requests.length, 1, "a move neither DELETEs nor relaunches the coglet");
  assert.ok(it.element.engaged);
  for (const timer of pending) assert.ok(timers.includes(timer), "the original question timeout remains tracked");
  it.told({ say: "Here is your answer." });
  assert.ok(pending.some(timer => !timers.includes(timer)), "the answer settles the original question");
  it.element.isConnected = false; it.element.disconnectedCallback();
  assert.equal(requests.length, 1, "real removal also waits for the checkpoint");
  await settle();
  assert.equal(requests.length, 2);
  assert.equal(requests[1][1].method, "DELETE", "confirmed removal tears down the coglet");
});

test("last tab removal and later reappearance renew the real Worker's arbitration", async () => {
  stand("core.js", "export const loadCore = async () => ({ command: () => ({}) });");
  stand("link.js", `export const openSocket = (_, register, { frame, closed }) => {
    const messages = []; globalThis.faceConnections.push(messages);
    const send = message => messages.push(message);
    send.end = () => closed("lost");
    globalThis.faceServer = frame;
    queueMicrotask(() => frame({ type: "registered", runtime_id: "face-test", features: ["face-arbitration-v1"] }));
    return send;
  }, openStream = openSocket, signedOut = () => false;`);
  const fetchBefore = globalThis.fetch;
  globalThis.fetch = async () => new Response(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0),
    { headers: { "content-type": "application/wasm" } });
  const posted = [];
  globalThis.self = { location: { href: "http://page.test/worker.js", origin: "http://page.test" },
    postMessage: message => posted.push(message) };
  globalThis.faceConnections = [];
  await import(pathToFileURL(`${js}/worker.js`));
  globalThis.faceSend = data => self.onmessage({ data });
  await settle();
  globalThis.fetch = fetchBefore;
  const element = new Babybear();
  element.connectedCallback();
  assert.equal(faceConnections.length, 1);
  assert.equal(faceConnections[0].filter(m => m.type === "face_join").length, 1);
  const first = "a".repeat(32), second = "b".repeat(32);
  faceServer({ type: "face_joined", generation: first });
  element.isConnected = false; element.disconnectedCallback();
  await settle(); // The ordinary last-consumer microtask leaves.
  assert.deepEqual(faceConnections[0].at(-1), { type: "face_leave", generation: first });
  element.isConnected = true; element.connectedCallback();
  await settle();
  pass(1000);
  await settle();
  assert.equal(faceConnections.length, 2, "reappearing renews rather than staying in local fallback");
  assert.equal(faceConnections[0].filter(m => m.type === "face_join").length, 1);
  assert.equal(faceConnections[1].filter(m => m.type === "face_join").length, 1);
  faceServer({ type: "face_joined", generation: second });
  faceServer({ type: "face_state", generation: second, request: 1, revision: 1,
    winner_generation: second, winner_kind: "web", lease_ms: 15000 });
  assert.deepEqual(posted.findLast(m => m.type === "face").state,
    { active: true, theirs: false, winner_kind: "web" });
  element.isConnected = false; element.disconnectedCallback();
  await settle();
  delete globalThis.faceSend;
});

test("removing the last tab element leaves and unwatches; reattachment retains one participation", async () => {
  globalThis.joined = []; globalThis.left = 0;
  const a = new Babybear(), b = new Babybear();
  a.connectedCallback(); b.connectedCallback();
  assert.deepEqual(globalThis.joined, ["web"], "one page joins for both drawable consumers");
  assert.equal(globalThis.faceWatchers.size, 2);
  a.isConnected = false; a.disconnectedCallback();
  assert.equal(globalThis.left, 0, "the other element still draws");
  b.isConnected = false; b.disconnectedCallback();
  await settle();
  assert.equal(globalThis.left, 1);
  assert.equal(globalThis.faceWatchers.size, 0, "no detached face watcher remains");
  a.isConnected = true; a.connectedCallback();
  assert.deepEqual(globalThis.joined, ["web", "web"], "reattachment asks the runtime, which enforces one join per connection");
  assert.equal(globalThis.faceWatchers.size, 1);
  a.isConnected = false; a.disconnectedCallback();
  a.isConnected = true; a.connectedCallback(); // Moving within the document.
  await settle();
  assert.equal(globalThis.left, 1, "a synchronous DOM move never leaves the connection");
  assert.deepEqual(globalThis.joined, ["web", "web"], "a move needs no second join");
  assert.equal(globalThis.faceWatchers.size, 1);
  a.isConnected = false; a.disconnectedCallback();
  await settle();
  assert.equal(globalThis.left, 2);
  assert.equal(globalThis.faceWatchers.size, 0);
  await settle();
  delete globalThis.joined;
});

test("avatar requests use a private callback and are absent from public answer events", async () => {
  const it = await bear();
  const delivered = [], publicAnswers = [];
  it.element.avatarSession = { scope: () => ({ conversation: 'chat-a' }), deliver: value => delivered.push(value) };
  it.element.addEventListener('cogent-answer', event => publicAnswers.push(event.detail));
  const avatar = { conversation: 'chat-a', calls: [{ name: 'avatar_make', arguments: { brief: 'make main #123456' } }] };
  it.told({ say: 'Preparing.', avatar });
  await settle();
  assert.deepEqual(delivered, [avatar]);
  assert.equal(publicAnswers.length, 1);
  assert.equal('avatar' in publicAnswers[0], false);
  it.element.dispatchEvent(new CustomEvent('cogent-answer', { detail: { avatar } }));
  assert.equal(delivered.length, 1, 'synthetic events are not a dispatch channel');
  it.told({ say: 'Late.', late: true, avatar });
  await settle();
  assert.equal(delivered.length, 1);
});

async function planning() {
  const it = await bear(), ran = [];
  it.sent = globalThis.emitted = [];
  let release;
  it.element.tools = async (name, args, live) => {
    ran.push(name);
    if (name === "page_act") await new Promise((resolve) => { release = resolve; });
    return { ok: name, live: live() };
  };
  it.element.ask("Put the toys in the middle.");
  return Object.assign(it, { ran, finish: () => release() });
}
const call = (id, name) => ({ id, name, args: {} });

test("page tools run for the open question, and their results go back", async () => {
  const it = await planning();
  assert.equal(it.sent.at(-1).tools, true);
  it.told({ tools: [call("1", "page_query")] });
  await settle();
  assert.deepEqual(it.sent.at(-1).tool_result, { results: [{ id: "1", result: { ok: "page_query", live: true } }] });
  // Working is no silence: the minute starts again with every step.
  pass(50_000);
  it.told({ tools: [call("2", "page_look")] });
  await settle();
  pass(50_000);
  assert.ok(!it.part("#bubble").textContent.includes("no answer"));
  it.told({ say: "Done." });
  await settle();
  it.says("Done.");
});

for (const [name, stop] of [
  ["Escape", (it) => it.element.shadowRoot.dispatchEvent(Object.assign(new Event("keydown"), { key: "Escape" }))],
  ["a new question", (it) => it.element.ask("Stop.")],
]) {
  test(`${name} stops the page tools of the question before`, async () => {
    const it = await planning();
    it.told({ tools: [call("1", "page_act"), call("2", "page_query")] });
    await settle();
    stop(it);
    const sent = it.sent.length;
    it.finish();
    await settle();
    assert.deepEqual(it.ran, ["page_act"]);
    assert.equal(it.sent.length, sent, "nothing goes back");
  });
}

test("Escape before the first page tool request runs none of it", async () => {
  const it = await planning();
  it.element.shadowRoot.dispatchEvent(Object.assign(new Event("keydown"), { key: "Escape" }));
  const sent = it.sent.length;
  it.told({ tools: [call("1", "page_act")] });
  await settle();
  assert.deepEqual(it.ran, []);
  assert.equal(it.sent.length, sent, "nothing goes back");
  it.told({ say: "Moved it.", do: ["move ball 1 1"] });
  await settle();
  assert.ok(!it.part("#bubble").textContent.includes("Moved it."));
  pass(60_000);
  assert.ok(!it.part("#bubble").textContent.includes("no answer"));
});

test("a page without tools says so by saying nothing", async () => {
  const it = await bear();
  const sent = globalThis.emitted = [];
  it.element.ask("Hi");
  assert.equal("tools" in sent.at(-1), false);
});

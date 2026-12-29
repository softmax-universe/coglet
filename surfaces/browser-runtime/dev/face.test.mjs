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
stand("babybear/draw.js", "export const draw = (_, pose) => { globalThis.drawn = pose; };");
stand("babybear/turn.js", "export const takeTurn = () => () => {}, watchTurn = () => {};");
// What Cogora offers. A check changes it and then `tell`s the page.
globalThis.cogora = { speaks: true, hears: true };
const tell = () => globalThis.dispatchEvent(new Event("babybear-voice"));
stand("babybear/stream.js", `export const offer = async () => {}, ready = () => false, giveUp = () => {},
  streams = () => globalThis.cogora.hears === true, hears = () => globalThis.cogora.hears,
  talk = () => { throw new Error("nobody talks here"); };`);
stand("babybear/aloud.js", `export const follow = () => () => {}, offer = () => {}, warm = () => {},
  speaks = () => globalThis.cogora.speaks === true, voice = () => globalThis.cogora.speaks,
  held = () => Boolean(globalThis.cogora.held),
  utter = (on) => { globalThis.uttered = on; return { write: () => true, stop: () => { globalThis.stopped = true; } }; };`);
stand("coglet-runtime.js", `export const check = () => {}, cogora = "http://cogora.invalid", emit = () => {},
  watch = (tell) => { globalThis.runtime = tell; };`);
stand("softmax-app.js", "export const watchSoftmaxApp = () => {};");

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
  getAttribute(name) { return this.attributes.get(name) ?? null; }
  hasAttribute(name) { return this.attributes.has(name); }
  getContext() { return {}; }
  focus() {}
  attachShadow() {
    const parts = new Map();
    this.shadowRoot = Object.assign(new EventTarget(), {
      querySelector: (selector) => parts.get(selector) ?? parts.set(selector, new Node()).get(selector),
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
  customElements: { define: (_, element) => { Babybear = element; } },
  matchMedia: () => Object.assign(new EventTarget(), { matches: false }),
  MutationObserver: class { constructor(tell) { this.tell = tell; } observe(node) { observers.push({ node, tell: this.tell }); } },
  ResizeObserver: class { observe() {} },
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
async function bear({ running = true, cogora = {}, onDevice = false, early = true } = {}) {
  timers = [];
  globalThis.cogora = { speaks: true, hears: true, ...cogora };
  browsers.length = 0;
  page = new EventTarget(); // Earlier bears are gone.
  const element = new Babybear();
  element.setAttribute("always", "");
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

test("news survives a checked answer without bypassing its completion gate", async () => {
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
  it.says("Placement could not be verified.\n\nA new note arrived.");
});

for (const replacement of [undefined, "Placement could not be verified."]) {
  test(`news received during checked actions survives their ${replacement ? "failure" : "success"}`, async () => {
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
    it.says(`${replacement ?? "Done."}\n\nA new note arrived.\n\nAnother note arrived.`);
    // Once shown with the answer, the news is not pending any more.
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

// Babybear's face after a failed answer, without a browser or a Cogora:
//
//   node --test dev/face.test.mjs
//
// The element (web/js/babybear.js) and its poses (web/js/babybear/pose.js) are the real
// ones. The page, the clock and whatever draws, listens, speaks or connects are stand-ins.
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
stand("babybear/draw.js", "export const draw = () => {};");
stand("babybear/turn.js", "export const takeTurn = () => () => {}, watchTurn = () => {};");
stand("babybear/stream.js", "export const offer = async () => {};");
stand("babybear/aloud.js", "export const follow = () => () => {}, offer = () => {}, speaks = () => false, warm = () => {};");
stand("babybear/voice.js", `export const canListen = async () => false, canSpeak = false, early = () => 0,
  hush = () => {}, listen = () => {}, speak = () => {};`);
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
const observers = [];
Object.assign(globalThis, {
  HTMLElement: Node,
  customElements: { define: (_, element) => { Babybear = element; } },
  matchMedia: () => Object.assign(new EventTarget(), { matches: false }),
  MutationObserver: class { constructor(tell) { this.tell = tell; } observe(node) { observers.push({ node, tell: this.tell }); } },
  ResizeObserver: class { observe() {} },
  addEventListener: () => {},
  localStorage: { getItem: () => null, setItem() {} },
  devicePixelRatio: 1,
  fetch: async () => ({ ok: true, status: 200, json: async () => ({ coglet_id: "c1" }) }),
});
await import(pathToFileURL(`${js}/babybear.js`));

/** A bear on a page. With `running`, its coglet runs. */
async function bear({ running = true } = {}) {
  timers = [];
  const element = new Babybear();
  element.setAttribute("always", "");
  element.setAttribute("early", ""); // It shows before its coglet runs.
  element.connectedCallback();
  if (running) globalThis.runtime({ event: "connected", runtime: "r1", path: "/user/someone/runtimes/tab" });
  // Without a coglet, this is what lets it show: a try to connect that failed.
  else globalThis.runtime({ event: "disconnected" });
  await settle();
  const part = (selector) => element.shadowRoot.querySelector(selector);
  return {
    element,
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

test("no coglet comes to answer", async () => {
  const it = await bear({ running: false });
  it.element.ask("hello");
  it.looks("thinking");
  pass(60_000);
  it.says("I cannot reach my Cogent right now. Please ask me again in a moment.");
  recovers(it);
});

// Real main-thread and Worker modules, with only DOM, transport and core fakes.
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

test("legacy adapter reconnect resamples visibility through the main thread and Worker", async () => {
  const js = mkdtempSync(`${tmpdir()}/adapter-reconnect-`);
  const intervals = new Set();
  const oldSet = globalThis.setInterval, oldClear = globalThis.clearInterval;
  globalThis.setInterval = (f) => { intervals.add(f); return f; };
  globalThis.clearInterval = (f) => intervals.delete(f);
  let frame, closed, workerSelf;
  const sent = [], pending = [];
  const features = ["page-adapter-v1"];
  globalThis.testTransport = {
    open(receive, disconnect) {
      frame = receive; closed = disconnect;
      queueMicrotask(() => frame({ type: "registered", runtime_id: "r1", features }));
      return message => sent.push(message);
    },
  };
  try {
    cpSync(new URL("../web/js", import.meta.url), js, { recursive: true });
    writeFileSync(`${js}/package.json`, '{"type":"module"}');
    writeFileSync(`${js}/core.js`, "export const loadCore = async () => ({ command: () => ({}) });");
    writeFileSync(`${js}/link.js`, `export const openSocket = (url, register, {frame, closed}) =>
      globalThis.testTransport.open(frame, closed), openStream = openSocket, signedOut = () => false;`);
    globalThis.parent = globalThis;
    globalThis.location = { protocol: "https:", origin: "https://page.test" };
    globalThis.addEventListener = () => {};
    globalThis.document = { hidden: false, hasFocus: () => true, head: {},
      addEventListener() {}, querySelector: s => s === "meta[name=cogora]" ? { content: "https://page.test" } : null,
      querySelectorAll: () => [] };
    globalThis.MutationObserver = class { observe() {} };
    globalThis.Worker = class {
      constructor() {
        workerSelf = { location: { href: "https://page.test/worker.js", origin: "https://page.test" },
          postMessage: data => queueMicrotask(() => this.onmessage({ data })) };
        globalThis.self = workerSelf;
      }
      postMessage(data) {
        if (workerSelf.onmessage) workerSelf.onmessage({ data }); else pending.push(data);
      }
      terminate() {}
    };
    const runtime = await import(pathToFileURL(`${js}/coglet-runtime.js`));
    runtime.registerPageAdapter({ describe: () => ({ text: "" }), act: () => ({ payload_json: "{}" }) });
    globalThis.fetch = async () => new Response(Uint8Array.of(0,97,115,109,1,0,0,0),
      { headers: { "content-type": "application/wasm" } });
    await import(pathToFileURL(`${js}/worker.js`));
    for (let i = 0; i < 100 && !frame; i++) await new Promise(setImmediate);
    assert.ok(frame, "Worker connected");
    for (const data of pending) workerSelf.onmessage({ data });
    await new Promise(setImmediate);
    assert.deepEqual(sent.filter(m => m.type === "page_visibility").at(-1),
      { type: "page_visibility", visible: true });
    closed("lost");
    await new Promise(setImmediate);
    const before = sent.length;
    // No focus/visibility event: reconnect alone must publish current state.
    const oldFrame = frame;
    for (let i = 0; i < 150 && frame === oldFrame; i++) await new Promise(r => setTimeout(r, 10));
    assert.notEqual(frame, oldFrame, "Worker opens a new transport after disconnect");
    await new Promise(setImmediate);
    assert.deepEqual(sent.slice(before), [{ type: "page_visibility", visible: true }]);
    assert.equal(intervals.size, 0, "legacy support must not enable periodic focus refresh");
    closed("lost again");
    await new Promise(setImmediate);
    document.hidden = true;
    const hiddenBefore = sent.length;
    const secondFrame = frame;
    for (let i = 0; i < 150 && frame === secondFrame; i++) await new Promise(r => setTimeout(r, 10));
    assert.notEqual(frame, secondFrame);
    await new Promise(setImmediate);
    assert.deepEqual(sent.slice(hiddenBefore), [{ type: "page_visibility", visible: false }],
      "reconnect samples the DOM rather than retaining the previous visible state");
    runtime.close();
  } finally {
    globalThis.setInterval = oldSet; globalThis.clearInterval = oldClear;
    rmSync(js, { recursive: true, force: true });
  }
});

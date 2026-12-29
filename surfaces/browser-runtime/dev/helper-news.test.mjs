// Headless UI regression, no server binary: node --test dev/helper-news.test.mjs
// Playwright must be installed. Only the runtime, clock, drawing and voice are stand-ins.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { test } from "node:test";
const { chromium } = createRequire(import.meta.url)("playwright");

test("superseded helper news preserves the current question, timer and streaming reader", async () => {
  const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH, args: ["--no-sandbox"] });
  try {
    const page = await browser.newPage();
    const stubs = {
      "babybear/draw.js": "export const draw = () => {};",
      "babybear/expressions.js": "export default {};",
      "babybear/pose.js": "export class Player { showing = 'idle'; show(n) { this.showing = n; } pose() { return {}; } }",
      "babybear/turn.js": "export const takeTurn = () => () => {}, watchTurn = () => {};",
      "babybear/stream.js": "export const offer = () => {};",
      "babybear/aloud.js": `export const offer = () => {}, warm = () => {}, speaks = () => true;
        export const follow = (_, tell) => { const r = { tell, stopped: false }; window.readers.push(r); return () => { r.stopped = true; }; };`,
      "babybear/voice.js": `export const canListen = () => true, canSpeak = () => false, early = () => 0,
        hush = () => {}, listen = (_, __, done) => { window.heard = done; return { finish() {}, cancel() { done(""); return true; } }; }, soundHeld = () => false, speak = () => {};`,
      "coglet-runtime.js": `export const cogora = location.origin, check = () => {},
        emit = (_, payload) => window.submits.push(JSON.parse(payload.text)), watch = tell => { window.runtime = tell; };`,
      "softmax-app.js": "export const watchSoftmaxApp = () => {};",
    };
    await page.route("http://helper.test/**", async route => {
      const path = new URL(route.request().url()).pathname.slice(1);
      let body = stubs[path];
      if (path === "v1/connect/cogent") body = JSON.stringify({ path: "/user/test/cogent/babybear" });
      else if (path.startsWith("v1/")) body = JSON.stringify({ coglet_id: "c1" });
      else if (!path) body = '<script type="module" src="/babybear.js"></script>';
      else body ??= await readFile(new URL(`../web/js/${path}`, import.meta.url), "utf8");
      await route.fulfill({ body, contentType: path.startsWith("v1/") ? "application/json" : path ? "text/javascript" : "text/html" });
    });
    await page.addInitScript(() => {
      window.readers = []; window.submits = []; window.questionTimers = [];
      const later = window.setTimeout, clear = window.clearTimeout;
      window.setTimeout = (run, ms, ...args) => {
        const id = later(run, ms, ...args);
        if (ms === 60000) questionTimers.push({ id, run, cleared: false });
        return id;
      };
      window.clearTimeout = id => { const t = questionTimers.find(t => t.id === id); if (t) t.cleared = true; clear(id); };
      window.requestAnimationFrame = () => 0;
    });
    await page.goto("http://helper.test/");
    await page.evaluate(async () => {
      await customElements.whenDefined("coglet-babybear");
      const bear = window.bear = document.createElement("coglet-babybear");
      bear.setAttribute("always", ""); bear.setAttribute("cogent", "cogent");
      bear.addEventListener("cogent-ready", () => { window.launched = true; });
      document.body.append(bear);
      window.answers = []; bear.addEventListener("cogent-answer", e => answers.push(e.detail));
      window.runtime({ event: "connected", runtime: "r1", path: "/user/test/runtimes/tab" });
    });
    await page.waitForFunction(() => window.launched, undefined, { polling: 20, timeout: 5000 });
    const result = await page.evaluate(async () => {
      bear.ask("first"); bear.ask("second");
      const reader = readers.at(-1), timer = questionTimers.at(-1);
      const news = 'helper: "\\\u0001'.repeat(300);
      bear.textContent = JSON.stringify({ news });
      await new Promise(resolve => queueMicrotask(resolve));
      const bubble = bear.shadowRoot.querySelector("#bubble");
      const kept = bear.engaged && !timer.cleared && !reader.stopped && answers.length === 0 && bubble.textContent === news;
      reader.tell("Second answer streaming");
      const streaming = bubble.textContent === "Second answer streaming";
      bear.textContent = JSON.stringify({ say: "Second answer", do: [] });
      await new Promise(resolve => queueMicrotask(resolve));
      const repeated = bubble.textContent === `Second answer\n\n${news}` && answers[0].say === "Second answer";
      return { kept, streaming, repeated, settled: !bear.engaged && timer.cleared && reader.stopped && answers.length === 1 };
    });
    assert.deepEqual(result, { kept: true, streaming: true, repeated: true, settled: true });
    assert.equal(await page.evaluate(() => submits.at(-1).cogent), "/user/test/cogent/babybear");
    // What comes while the microphone is on is told after what was said is answered, or
    // at once if nothing was said. So is the news at the end of an answer.
    const heard = await page.evaluate(async () => {
      const bubble = bear.shadowRoot.querySelector("#bubble"), mic = bear.shadowRoot.querySelector("#mic");
      const render = async (shown) => {
        bear.textContent = JSON.stringify(shown);
        await new Promise(resolve => queueMicrotask(resolve));
      };
      const shown = [];
      for (const [said, update] of [
        ["a question", { news: "News while listening" }],
        ["a question", { say: "Old.\n\nJoined news", news_tail: 11, do: [] }],
        ["", { news: "News and silence" }],
        ["", { say: "Old.\n\nJoined news", news_tail: 11, do: [] }],
      ]) {
        mic.click();
        await render(update);
        window.heard(said);
        if (said) await render({ say: "Answer", do: [] });
        shown.push(bubble.textContent);
      }
      // A typed question ends the listening.
      mic.click();
      await render({ news: "News before typing" });
      bear.ask("typed");
      await render({ say: "Typed answer", do: [] });
      shown.push(bubble.textContent);
      await render({ say: "Later", do: [] });
      shown.push(bubble.textContent);
      return shown;
    });
    assert.deepEqual(heard, [
      "Answer\n\nNews while listening",
      "Answer\n\nJoined news",
      "News and silence",
      "Old.\n\nJoined news",
      "Typed answer\n\nNews before typing",
      "Later",
    ]);
    // A news-only update must not cancel the unanswered question's actual deadline.
    assert.equal(await page.evaluate(async () => {
      bear.ask("third");
      const timer = questionTimers.at(-1);
      bear.textContent = JSON.stringify({ news: "Another helper update" });
      await new Promise(resolve => queueMicrotask(resolve));
      timer.run();
      return bear.shadowRoot.querySelector("#bubble").textContent;
    }), "I got no answer. Please ask me again.\n\nAnother helper update");
  } finally { await browser.close(); }
});

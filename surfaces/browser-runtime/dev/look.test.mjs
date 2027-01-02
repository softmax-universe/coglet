// The look at a page (web/js/look.js), in Chromium, without a router or a model: on a plain
// page with <coglet-babybear look>, and on a page of another origin with Softmax Connect.
// The real face, frame and embedding script run. The runtime is a stand-in, which answers
// each question from the look that came with it.
//
//   npm install --prefix /tmp/room-test playwright@1.65.2
//   NODE_PATH=/tmp/room-test/node_modules node surfaces/browser-runtime/dev/look.test.mjs
import assert from "node:assert/strict";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire } from "node:module";

const { chromium } = createRequire(import.meta.url)("playwright");
const web = new URL("../web/", import.meta.url);
const faces = new URL("../../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json", import.meta.url);

const RUNTIME = `
  export const cogora = location.origin;
  window.submitted = [];
  export const check = () => {}, reportPage = () => {}, leaveFace = () => {}, joinFace = () => {}, watchFace = () => {}; export const watchConnect = () => () => {}, watchAppearance = () => () => {};
  export const watch = (tell) => setTimeout(tell, 0, { event: "connected", runtime: "r", path: "/user/u/x" });
  export function emit(_, { text }) {
    const question = JSON.parse(text);
    window.submitted.push(question);
    if (window.holdAnswers) return;
    const price = /Honey costs (\\d+)/.exec(question.page ?? "")?.[1];
    document.querySelector("coglet-babybear").textContent = JSON.stringify({ say: price ? "It costs " + price + "." : "I cannot see that." });
  }`;

const SHOP = `<h1>The honey shop</h1>
  <p>Honey costs <b>12</b> euros.</p>
  <p>Open <a href="/hours?token=LINK_SECRET">every day</a>.</p>
  <button aria-expanded="false">Menu</button> <button disabled>Buy now</button>
  <label><input type="checkbox" checked> Gift wrap</label>
  <label>Your name <input value="FIELD_SECRET"></label>
  <label>Password <input type="password" value="PASSWORD_SECRET" aria-label="PASSWORD_NAME"></label>
  <input type="hidden" value="HIDDEN_INPUT_SECRET">
  <label>Note <textarea>AREA_SECRET</textarea></label>
  <label>Size <select><option selected>OPTION_SECRET</option></select></label>
  <div contenteditable aria-label="Message">EDIT_SECRET</div>
  <div role="textbox" aria-label="Search">ROLE_SECRET</div>
  <p style="display:none">NONE_SECRET</p><p style="visibility:hidden">INVISIBLE_SECRET</p>
  <p style="opacity:0">FADED_SECRET</p><p hidden>ATTRIBUTE_SECRET</p><p aria-hidden="true">ARIA_SECRET</p>
  <p style="position:absolute;left:-9999px">OFFSCREEN_SECRET</p>
  <p style="position:absolute;width:1px;height:1px;overflow:hidden">CLIPPED_SECRET</p>
  <p style="font-size:0">TINY_SECRET</p>
  <details><summary>Terms</summary><p>CLOSED_SECRET</p></details>
  <div data-babybear-private><p id="private">PRIVATE_SECRET</p><a href="/x">PRIVATE_LINK</a></div>
  <button aria-labelledby="private">Safe</button>
  <div style="display:none"><span id="gone">GONE_SECRET</span></div><button aria-labelledby="gone">Fine</button>
  <div contenteditable id="draft">DRAFT_SECRET</div><button aria-labelledby="draft">Send</button>
  <div id="shadowed"></div><script>shadowed.attachShadow({ mode: "open" }).innerHTML = "<p>In a shadow root</p>";</script>
  <iframe title="A map" srcdoc="<p>FRAME_SECRET</p>"></iframe>`;

async function serve(handler) {
  const server = createServer(handler).listen(0, "127.0.0.1");
  await once(server, "listening");
  return { url: `http://127.0.0.1:${server.address().port}`, close: () => { server.closeAllConnections(); server.close(); } };
}
const send = (response, type, body, status = 200) => response.writeHead(status, { "content-type": type }).end(body);
const html = (response, body) => send(response, "text/html; charset=utf-8", `<!doctype html><title>TITLE_SECRET</title><body>${body}`);

const host = await serve(async (request, response) => {
  const { pathname } = new URL(request.url, "http://host");
  if (pathname === "/plain") return html(response, `${SHOP}<coglet-babybear always floating look></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>`);
  if (pathname === "/unread") return html(response, `${SHOP}<coglet-babybear always floating></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>`);
  if (pathname === "/v1/connect") return send(response, "application/json", JSON.stringify({ state: "account", cogent: "/user/u/cogent" }));
  if (pathname.endsWith("/coglets")) return send(response, "application/json", JSON.stringify({ coglet_id: "c" }));
  if (pathname === "/runtime/js/coglet-runtime.js") return send(response, "text/javascript", RUNTIME);
  if (pathname === "/runtime/js/babybear/expressions.js") return send(response, "text/javascript", `export default ${await readFile(faces)}`);
  if (!pathname.startsWith("/runtime/")) return send(response, "text/plain", "", 404);
  try {
    const content = await readFile(new URL(pathname.slice(9), web));
    send(response, pathname.endsWith(".js") ? "text/javascript" : "text/html; charset=utf-8", content);
  } catch { send(response, "text/plain", "", 404); }
});
// Another origin than the host's.
const site = await serve((request, response) => html(response, `${SHOP}
  <script src="${host.url.replace("127.0.0.1", "localhost")}/runtime/js/connect.js" ${request.url === "/on" ? "data-look" : ""} async></script>`));

const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
async function visit(url) {
  const page = await browser.newPage({ viewport: { width: 900, height: 900 } });
  page.on("pageerror", (error) => assert.fail(error));
  await page.goto(url);
  return page;
}
/** Asks in `frame`, and returns what was submitted and what the bear then says. */
async function ask(frame, inside) {
  await frame.locator("coglet-babybear #bear").click();
  await frame.locator("coglet-babybear input").fill("What does honey cost?");
  await frame.locator("coglet-babybear input").press("Enter");
  await inside.waitForFunction(() => window.submitted.length);
  return { question: await inside.evaluate(() => window.submitted[0]), said: await frame.locator("coglet-babybear #bubble").textContent() };
}

function reads(look) {
  for (const line of [/^heading1 "The honey shop" \d+ \d+ \d+ \d+$/m, /^text "Honey costs 12 euros\." /m, /^link "every day" /m,
    /^button "Menu" collapsed /m, /^button "Buy now" disabled /m, /^checkbox "Gift wrap" checked /m, /^textbox "Your name" /m,
    /^textbox "Note" /m, /^combobox "Size" /m, /^textbox "Message" /m, /^textbox "Search" /m, /^button "Terms" collapsed /m,
    /^button "Safe" /m, /^button "Send" /m, /^text "In a shadow root" /m, /^frame "A map" /m]) assert.match(look, line);
  assert.doesNotMatch(look, /SECRET|PRIVATE|PASSWORD/);
}

try {
  const plain = await visit(`${host.url}/plain`);
  const there = await ask(plain, plain);
  reads(there.question.page);
  assert.equal(there.said, "It costs 12.");
  console.log("ok a plain page with <coglet-babybear look>");

  // A late look must not send an old question after its replacement (or its image parts).
  const racing = await visit(`${host.url}/plain`);
  await racing.locator("coglet-babybear #bear").click();
  await racing.evaluate(() => {
    window.looks = [];
    document.querySelector("coglet-babybear").page = () => new Promise((resolve) => looks.push(resolve));
  });
  for (const text of ["Question A", "Question B"]) {
    await racing.locator("coglet-babybear input").fill(text);
    await racing.locator("coglet-babybear input").press("Enter");
  }
  assert.equal(await racing.evaluate(() => looks.length), 2);
  await racing.evaluate(async () => { looks[1]("Honey costs 23"); await Promise.resolve(); });
  await racing.waitForFunction(() => submitted.length === 1);
  await racing.evaluate(async () => { looks[0]("Honey costs 99"); await Promise.resolve(); });
  assert.deepEqual(await racing.evaluate(() => submitted.map(({ text, page }) => ({ text, page }))),
    [{ text: "Question B", page: "Honey costs 23" }]);
  assert.equal(await racing.locator("coglet-babybear #bubble").textContent(), "It costs 23.");
  console.log("ok delayed questions cannot supersede newer questions");

  // An answer to A cannot settle B while B is still waiting for its page.
  const pending = await visit(`${host.url}/plain`);
  await pending.locator("coglet-babybear #bear").click();
  await pending.evaluate(() => { window.holdAnswers = true; });
  await pending.locator("coglet-babybear input").fill("Question A");
  await pending.locator("coglet-babybear input").press("Enter");
  await pending.waitForFunction(() => submitted.length === 1);
  await pending.evaluate(() => {
    document.querySelector("coglet-babybear").page = () => new Promise((resolve) => { window.finishLook = resolve; });
  });
  await pending.locator("coglet-babybear input").fill("Question B");
  await pending.locator("coglet-babybear input").press("Enter");
  await pending.evaluate(() => { document.querySelector("coglet-babybear").textContent = JSON.stringify({ say: "Old answer A" }); });
  await pending.waitForTimeout(50); // Let the answer's MutationObserver run before the look.
  assert.notEqual(await pending.locator("coglet-babybear #bubble").textContent(), "Old answer A");
  await pending.evaluate(() => { window.holdAnswers = false; finishLook("Honey costs 31"); });
  await pending.waitForFunction(() => submitted.length === 2);
  assert.deepEqual(await pending.evaluate(() => submitted.map(({ text }) => text)), ["Question A", "Question B"]);
  assert.equal(await pending.locator("coglet-babybear #bubble").textContent(), "It costs 31.");
  console.log("ok an older answer cannot cancel a pending question");

  // Optional page providers can fail without swallowing a question or reviving an old one.
  const failing = await visit(`${host.url}/plain`);
  await failing.locator("coglet-babybear #bear").click();
  await failing.evaluate(() => {
    window.rejectLooks = [];
    document.querySelector("coglet-babybear").page = () => new Promise((_, reject) => rejectLooks.push(reject));
  });
  for (const text of ["Question A", "Question B"]) {
    await failing.locator("coglet-babybear input").fill(text);
    await failing.locator("coglet-babybear input").press("Enter");
  }
  await failing.evaluate(() => { rejectLooks[0](new Error("stale look failed")); });
  await failing.waitForTimeout(50);
  assert.equal(await failing.evaluate(() => submitted.length), 0);
  await failing.evaluate(() => { rejectLooks[1](new Error("current look failed")); });
  await failing.waitForFunction(() => submitted.length === 1);
  assert.deepEqual(await failing.evaluate(() => submitted.map(({ text, page }) => ({ text, page }))),
    [{ text: "Question B", page: undefined }]);
  assert.equal(await failing.locator("coglet-babybear #bubble").textContent(), "I cannot see that.");
  console.log("ok rejected looks fall back only for the current question");

  // Empty descendants must spend the same work budget as the outer page walk.
  for (const referenced of [false, true]) {
    const bounded = await visit(`${host.url}/unread`);
    const result = await bounded.evaluate((referenced) => {
      const spans = "<span></span>".repeat(30_000) + "<span>BEYOND_BUDGET</span>";
      document.body.innerHTML = referenced
        ? `<button aria-labelledby="label">Fallback</button><div id="label">${spans}</div>`
        : `<button>${spans}</button>`;
      let visits = 0;
      const original = window.getComputedStyle;
      window.getComputedStyle = (...args) => { visits++; return original(...args); };
      try { return { look: softmaxLook(document.body), visits }; }
      finally { window.getComputedStyle = original; }
    }, referenced);
    assert.ok(result.visits <= 20_000, `name traversal used ${result.visits} style reads`);
    assert.doesNotMatch(result.look, /BEYOND_BUDGET/);
    assert.match(result.look, /left out here\.$/);
    await bounded.close();
  }
  console.log("ok names and referenced labels share the traversal budget");

  const unread = await visit(`${host.url}/unread`);
  const nothing = await ask(unread, unread);
  assert.equal(nothing.question.page, undefined);
  console.log("ok without the attribute nothing is read");

  // Bounded, and what is in the window goes first.
  const long = await plain.evaluate(() => {
    // More than the 600 entries that are kept from outside the window.
    document.body.insertAdjacentHTML("beforeend", Array.from({ length: 800 }, (_, i) => `<p>Line ${i} ${"ж".repeat(60)}</p>`).join(""));
    scrollTo(0, document.body.scrollHeight);
    return softmaxLook(document.body);
  });
  assert.ok(Buffer.byteLength(long) <= 8192, `${Buffer.byteLength(long)} bytes`);
  assert.match(long, /Line 799 /);
  assert.match(long, /left out here\.$/);
  assert.doesNotMatch(long, /Babybear|Talk to me/);
  console.log("ok the look is bounded");

  await plain.evaluate(() => { document.designMode = "on"; });
  assert.doesNotMatch(await plain.evaluate(() => softmaxLook(document.body)), /honey|Line/);
  console.log("ok nothing of a document that can be edited");

  // Another face is on the computer: it has tools of its own.
  const beside = await visit(`${host.url}/plain`);
  await beside.evaluate(() => document.querySelector("coglet-babybear").setAttribute("words", ""));
  await beside.locator("coglet-babybear input").fill("What does honey cost?");
  await beside.locator("coglet-babybear input").press("Enter");
  await beside.waitForFunction(() => window.submitted.length);
  assert.equal(await beside.evaluate(() => window.submitted[0].page), undefined);
  console.log("ok nothing is read while another face is there");

  for (const [path, on] of [["/on", true], ["/off", false]]) {
    const page = await visit(`${site.url}${path}`);
    await page.evaluate(() => {
      window.told = [];
      addEventListener("message", ({ data }) => window.told.push(data));
    });
    const frame = page.frameLocator("iframe[title='Your Cogent']");
    await frame.locator("coglet-babybear #bear").waitFor();
    const inside = page.frames().find((f) => f.url().includes("/runtime/connect.html"));
    await inside.evaluate(() => {
      window.got = [];
      addEventListener("message", ({ data }) => window.got.push(data));
    });
    assert.equal(await page.locator("script[src$='look.js']").count(), 0, "nothing is read before a question");
    const seen = await ask(frame, inside);
    if (on) {
      reads(seen.question.page);
      assert.doesNotMatch(seen.question.page, /Your Cogent/);
      assert.equal(seen.said, "It costs 12.");
    } else {
      assert.equal(seen.question.page, undefined);
      assert.ok(!(await page.evaluate(() => window.told)).some((data) => data.cogent === "look"), "the frame asks for none");
      // Nor if it is asked for all the same, by the frame itself.
      await inside.evaluate(() => parent.postMessage({ cogent: "look", id: "x" }, "*"));
      await page.waitForTimeout(500);
      const got = await inside.evaluate(() => window.got);
      // Presence display publications are independent of data-look. No page
      // content or look reply is permitted when that opt-in is absent.
      assert.deepEqual(got.filter((message) => message.cogent !== "page"), []);
      for (const message of got) assert.equal(message.page, undefined);
      assert.equal(await page.locator("script[src$='look.js']").count(), 0);
    }
    console.log(`ok Connect on another origin, turned ${on ? "on" : "off"}`);
  }

  // Only the frame may ask: the site's own messages give nothing.
  const page = await visit(`${site.url}/on`);
  await page.frameLocator("iframe[title='Your Cogent']").locator("coglet-babybear #bear").waitFor();
  await page.evaluate(() => postMessage({ cogent: "look", id: "mine" }, "*"));
  await page.waitForTimeout(500);
  assert.equal(await page.locator("script[src$='look.js']").count(), 0);
  console.log("ok a message of another sender is not answered");
} finally {
  await browser.close();
  host.close();
  site.close();
}

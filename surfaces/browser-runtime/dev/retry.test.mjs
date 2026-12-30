// Softmax Connect in Chromium when requests fail, without a Cogora:
//
//   node dev/retry.test.mjs
//
// The frame (web/connect.html) and the bear that waits to be clicked are the real ones.
// /v1/connect, its sign-out, and what a met Cogent runs on, are stand-ins.
import assert from "node:assert/strict";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";

const { chromium } = createRequire(import.meta.url)("playwright");
const from = (path) => readFileSync(new URL(path, import.meta.url));
const stands = {
  "/js/babybear.js": "customElements.define('coglet-babybear', class extends HTMLElement { connectedCallback() { this.textContent = 'bear'; } talk() {} });",
  "/js/coglet-runtime.js": "export const watch = () => {}, leaveFace = () => {}, joinFace = () => {}, watchFace = () => {};",
  // As build.sh makes it.
  "/js/babybear/expressions.js": `export default ${from("../../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json")}`,
};

// What /v1/connect does next: each request takes the first of its method's list. "drop" cuts the
// connection, "page" is an error page, "refuse" is JSON that is not ok, "hold" waits for
// `release`, and with nothing left it works.
let plan, asked, state, release;
const server = createServer(async ({ method, url }, response) => {
  // A connection of its own for each request: Chromium sends one again by itself if a used one drops.
  const end = (status, type, text) => response.writeHead(status, { "content-type": type, connection: "close" }).end(text);
  if (url === "/") return end(200, "text/html", '<iframe src="/connect.html" width="304" height="500"></iframe>');
  if (url === "/v1/connect/sign-out") {
    asked.push("sign-out");
    const how = plan["sign-out"]?.shift();
    if (how === "drop") return response.socket.destroy();
    if (how === "error") return end(500, "text/plain", "");
    state = "nobody";
    return response.writeHead(204, { connection: "close" }).end(); // As Cogora answers.
  }
  if (url === "/v1/connect") {
    asked.push(method);
    const how = plan[method]?.shift();
    if (how === "drop") return response.socket.destroy();
    if (how === "page") return end(502, "text/html", "<h1>Bad gateway</h1>");
    if (how === "refuse") return end(503, "application/json", '{"state":"account"}');
    if (how === "hold") await new Promise((resolve) => { release = resolve; });
    if (method === "POST" && state === "nobody") state = "visitor";
    return end(200, "application/json", JSON.stringify({ state }));
  }
  try {
    end(200, url.endsWith(".js") ? "text/javascript" : "text/html", stands[url] ?? from(`../web${url}`));
  } catch { end(404, "text/plain", ""); }
}).listen(0, "127.0.0.1");
await once(server, "listening");
const browser = await chromium.launch();

let failed = false;
async function check(name, as, failures, body) {
  [plan, asked, state] = [failures, [], as];
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    const frame = page.frameLocator("iframe");
    await body(frame, (text) => frame.locator("#says").filter({ hasText: text }).waitFor({ timeout: 10_000 }));
    console.log(`ok   ${name}`);
  } catch (error) { failed = true; console.log(`FAIL ${name}: ${error.stack}`); }
  await context.close();
}
const posts = () => asked.filter((method) => method === "POST").length;

for (const how of ["drop", "page", "refuse"]) {
  await check(`a stranger gets the bear and then a Cogent after "${how}"`, "nobody", { GET: [how], POST: [how] }, async (frame, says) => {
    await says("nobody has adopted me");
    await frame.locator("#wake").click();
    await says("Please come back later");
    await frame.locator("#wake").click();
    await frame.locator("#adopt").waitFor();
    assert.equal(posts(), 2);
  });
}
await check("a stranger's frame asks without loading the runtime", "nobody", {}, async (frame, says) => {
  let loaded = false;
  frame.owner().page().on("request", (request) => { loaded ||= request.url().includes("coglet-runtime"); });
  await frame.locator("html").evaluate(() => location.reload());
  await says("nobody has adopted me");
  assert.equal(loaded, false);
});
await check("a failed GET after meeting is said, and a click tries again", "nobody", {}, async (frame, says) => {
  await says("nobody has adopted me");
  // The focus makes the frame ask too, so it has it before a failure is planned.
  await Promise.all([frame.owner().page().waitForResponse("**/v1/connect"), frame.locator("#says").click()]);
  plan.GET = ["drop"];
  await frame.locator("#wake").click();
  await says("Please come back later");
  await frame.locator("#wake").click();
  await frame.locator("#adopt").waitFor();
});
await check("clicks during an attempt start no other one", "nobody", { POST: ["hold"] }, async (frame, says) => {
  await says("nobody has adopted me");
  await frame.locator("#wake").click();
  await says("One moment");
  await frame.locator("#wake").click();
  await frame.locator("#wake").click();
  release();
  await frame.locator("#adopt").waitFor();
  assert.equal(posts(), 1);
});
await check("who is known gets the Cogent after failed GETs, without a click", "account", { GET: ["drop", "refuse"] }, async (frame) => {
  await frame.locator("#leave").waitFor({ timeout: 10_000 });
  assert.deepEqual(asked, ["GET", "GET", "GET", "POST"]);
});
for (const how of ["drop", "refuse"]) {
  await check(`who is known is told if the Cogent cannot be had after "${how}"`, "account", { POST: [how] }, async (frame, says) => {
    await says("Your Cogent is not available");
  });
}
for (const how of ["drop", "error"]) {
  await check(`a sign-out that fails with "${how}" is said, and a click tries again`, "account", { "sign-out": [how] }, async (frame, says) => {
    const inside = frame.locator("html");
    await frame.locator("#leave").waitFor({ timeout: 10_000 });
    await inside.evaluate(() => { window.stayed = true; }); // Gone after a reload.
    await frame.locator("#leave").click();
    await says("Signing out did not work");
    assert.ok(await inside.evaluate(() => window.stayed), "no reload");
    await frame.locator("#leave").click();
    await says("nobody has adopted me");
    assert.equal(asked.filter((each) => each === "sign-out").length, 2);
  });
}
await check("being online again does not wait for the timer", "nobody", { GET: ["drop", "drop", "drop", "drop"] }, async (frame) => {
  const inside = frame.locator("html");
  for (let i = 0; i < 40 && !await frame.locator("#wake").isVisible(); i++) {
    await inside.evaluate(async () => { dispatchEvent(new Event("online")); await new Promise((resolve) => setTimeout(resolve, 100)); });
  }
  assert.ok(await frame.locator("#wake").isVisible(), "within 4 s, and the timers alone take 15 s");
});

await browser.close();
server.closeAllConnections();
server.close();
process.exit(failed ? 1 : 0);

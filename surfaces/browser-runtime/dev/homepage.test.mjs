// The bear on another site's page, served by dev/homepage.mjs, against a real cogorad:
//
//   node dev/homepage.test.mjs COGORAD
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer, request } from "node:http";
import { createRequire } from "node:module";
import { homepage } from "./homepage.mjs";
import { serve } from "./server.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const listen = async (server) => { server.listen(0, "127.0.0.1"); await once(server, "listening"); return server.address().port; };
const cogora = await serve({ cogorad: process.argv[2] });

let counted = 0;
const counter = createServer((_, response) => { counted++; response.end(); });
const counting = `http://127.0.0.1:${await listen(counter)}/count.js`;
// Its script draws the page anew, as a framework may.
const site = createServer(({ url }, response) => {
  if (url === "/away") return response.writeHead(302, { location: counting }).end();
  if (url === "/astray") return response.writeHead(302, { location: `/.${new URL(counting).href.slice("http:".length)}` }).end();
  if (url === "/check.js") {
    response.writeHead(200, { "content-type": "text/javascript" });
    return response.end("window.scripts = document.scripts.length;");
  }
  const html = url === "/home";
  response.writeHead(html ? 200 : 404, { "content-type": html ? "text/html" : "text/plain", "x-frame-options": "SAMEORIGIN" });
  response.end(html && `<!doctype html><html><body><h1>Sent</h1><script defer src="/check.js"></script><script src="${counting}"></script><script>
    fetch("${counting}", { mode: "no-cors" }).catch(() => {});
    addEventListener("load", () => setTimeout(() => { document.body.innerHTML = "<h1>Drawn</h1>"; }, 300));
  </script></body></html>`);
});
const token = async () => "test"; // Here everyone on this computer is one user.
let running = true;
const server = homepage({ cogora: cogora.url, token, appRuns: async () => running, site: `http://127.0.0.1:${await listen(site)}` });
const port = await listen(server), url = `http://localhost:${port}`;
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  await page.goto(url);
  const bear = page.locator("coglet-babybear");
  await page.getByText("Drawn").waitFor();
  await bear.waitFor({ state: "attached" });
  await new Promise((resolve) => setTimeout(resolve, 1500));
  assert.equal(await bear.isVisible(), false, "the app's bear is there");
  running = false; await bear.waitFor();
  const { x, y, width, height } = await bear.locator("#bear").boundingBox(), view = page.viewportSize();
  assert.ok(x + width > view.width - 20 && y + height > view.height - 20, "it is in the corner");
  assert.equal(counted, 0, "the page reached somebody else");
  assert.equal(await page.evaluate(() => window.scripts), 3, "the page's scripts find it as it was sent");
  console.log("ok   the bear runs in the corner of the page");

  const status = (path, headers, method = "GET") => new Promise((resolve, reject) => {
    const asking = request({ host: "127.0.0.1", port, path, method, headers }, (response) => {
      response.resume(); resolve(response.statusCode);
    });
    asking.on("upgrade", (response, socket) => { socket.destroy(); resolve(response.statusCode); });
    asking.on("error", reject).end();
  });
  const host = `localhost:${port}`, upgrade = {
    host, connection: "Upgrade", upgrade: "websocket", "sec-websocket-version": "13", "sec-websocket-key": "AAAAAAAAAAAAAAAAAAAAAA==",
  };
  const socket = "/v1/runtimes/ws", elsewhere = "https://example.com";
  assert.equal(await status("/v1/runtimes", { host }), 200);
  assert.equal(await status("/v1/runtimes", { host: `example.com:${port}` }), 403, "another name for this computer");
  assert.equal(await status("/v1/runtimes", { host, origin: elsewhere }), 403);
  assert.equal(await status("/v1/runtimes", { host, "sec-fetch-site": "cross-site", "sec-fetch-dest": "document" }), 403);
  assert.equal(await status("/", { host, "sec-fetch-site": "cross-site", "sec-fetch-dest": "document" }), 302, "a link to it works");
  assert.equal(await status("/home", { host, "sec-fetch-site": "cross-site", "sec-fetch-dest": "document" }), 200);
  assert.equal(await status("/", { host, "sec-fetch-site": "cross-site", "sec-fetch-dest": "iframe" }), 403);
  const evil = new URL(counting).host, link = { host, "sec-fetch-site": "cross-site", "sec-fetch-dest": "document" };
  for (const path of [
    `//${evil}/v1/x`, `/x//${evil}/page`, `/.//${evil}/page`, `/x/..//${evil}/page`, `/\\${evil}/v1/x`, `/%2e//${evil}/v1/x`,
    `http://${evil}/v1/x`, "/x/../v1/runtimes", "/%2e/v1/runtimes", "/other",
  ]) assert.equal(await status(path, link), 403, path);
  for (const path of ["/away", "/astray"]) assert.equal(await status(path, { host }), 502, "a redirect to another host");
  assert.equal(counted, 0, "a link reached another host");
  assert.equal(await status(socket, { ...upgrade, origin: `http://${host}` }), 101);
  assert.equal(await status(socket, { ...upgrade, origin: elsewhere }), 403);
  assert.equal(await status(socket, upgrade), 403, "a browser always names the page");
  assert.equal(await status("/runtime/..%2f..%2fbuild.sh", { host }), 404);
  console.log("ok   other pages reach nothing through it");
} finally {
  await browser.close();
  for (const one of [server, site, counter]) { one.close(); one.closeAllConnections(); }
  await cogora.close();
}
process.exit(0);

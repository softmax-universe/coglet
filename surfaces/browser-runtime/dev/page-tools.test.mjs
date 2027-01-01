// The playground's page tools on the real room, in Chromium, without a router or a model:
//
//   npm install --prefix /tmp/room-test playwright@1.65.2
//   NODE_PATH=/tmp/room-test/node_modules node surfaces/browser-runtime/dev/page-tools.test.mjs
//
// It goes through what a planner does for "put the toys in the middle" (guests/planner.rs has
// the loop): query, act, query again, fix what was left, and judge by where things are.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire } from "node:module";

const { chromium } = createRequire(import.meta.url)("playwright");
const base = new URL("../", import.meta.url);
const server = createServer(async (req, res) => {
  try {
    const path = req.url === "/" ? "pages/playground.html" : req.url.replace(/^\/runtime\//, "web/");
    let content = await readFile(new URL(path, base));
    if (req.url === "/") content = content.toString().replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, "");
    res.setHeader("Content-Type", req.url.endsWith(".js") ? "text/javascript" : "text/html");
    res.end(content);
  } catch { res.writeHead(404).end(); }
}).listen(0, "127.0.0.1");
await new Promise((resolve) => server.once("listening", resolve));
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const result = await page.evaluate(async () => {
    const { World } = await import("/runtime/js/playground/world.js");
    const { runTool } = await import("/runtime/js/playground/tools.js");
    const world = new World({ head: () => ({ left: 0, right: 0, top: 0, bottom: 0 }), feel() {} });
    world.guest(true, true);
    const act = (lines, live) => world.act(lines, live);
    const tool = (name, args, live) => runTool(world, act, name, args, live);
    const toys = await tool("page_query", { kind: "toys" });
    // Move all but one, and one line that makes no sense.
    const lines = toys.things.slice(0, -1).map(({ id }, i) => `move ${id} ${36 + i * 4} 80`);
    const first = await tool("page_act", { lines: [...lines, "move moon 1 1"] });
    const left = (await tool("page_query", { kind: "toy" })).things.filter(({ x, y }) => y !== 80 || x < 36 || x > 66);
    const second = await tool("page_act", { lines: left.map(({ id }) => `> move ${id} 64 80`) });
    const after = await tool("page_query", { kind: "toy" });
    const stopped = await tool("page_act", { lines: ["lamp on"] }, () => false);
    return {
      toys, first, left, second, after, stopped, lamp: world.state.lamp,
      describe: await tool("page_describe", {}), tree: await tool("page_query", { name: "tree" }),
      look: await tool("page_look", { id: "cup" }), none: await tool("page_look", { id: "moon" }),
      photos: await tool("page_query", { kind: "photo", area: "sky" }),
      text: await tool("page_read", { id: "bees" }), nothing: await tool("page_read", { id: "constructor" }),
      all: await tool("page_query", {}),
    };
  });
  const { toys, after } = result;
  assert.deepEqual([toys.total, toys.shown], [8, 8]);
  assert.ok(toys.things.some(({ id }) => id === "crown") && toys.things.some(({ id }) => id === "cup"));
  assert.deepEqual(result.first.failed, ["move moon 1 1"]);
  assert.equal(result.first.done, 7);
  assert.equal(result.left.length, 1, "the query finds the one that was missed");
  assert.equal(result.second.changed.length, 1);
  assert.ok(after.things.every(({ x, y }) => y === 80 && x >= 36 && x <= 66), JSON.stringify(after));
  assert.deepEqual([result.stopped.failed, result.lamp], [["lamp on"], false]);
  assert.equal(result.describe.counts.toy, 8);
  assert.match(result.describe.actions, /move THING X Y/);
  assert.equal(result.tree.things[0].kind, "landmark");
  assert.equal(result.look.kind, "toy");
  assert.ok(result.none.error && result.nothing.error);
  assert.equal(result.photos.total, 3);
  assert.match(result.text.text, /^When a honeybee/);
  assert.ok(result.all.shown <= result.all.total && result.all.total > 15);
  console.log("PASS query, act, check and fix on the real room");
} finally {
  await browser.close();
  server.close();
}

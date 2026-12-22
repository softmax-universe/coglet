// Development server: signs users in, enrolls their tabs with a router, and
// launches coglets on them. Sign-in takes any name, so it binds to loopback.
import { randomBytes } from "node:crypto";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { pack } from "./pack.mjs";
import { startRouter } from "./router.mjs";

const root = new URL("../", import.meta.url);
const TYPES = { js: "text/javascript", html: "text/html", wasm: "application/wasm" };

export async function serve({ port = 0, build }) {
  const router = await startRouter(`${build}/dev-router`);
  const users = new Map(); // session cookie -> user
  const devices = new Map(); // device -> user
  const revoked = new Set(); // The router accepts a new invite for these; never ask.
  const runtimes = new Map(); // runtime id -> {res, user}
  const launched = new Map(); // runtime id -> Map(coglet -> launch)
  const reports = [];
  const watchers = new Set();
  const guest = (wasm, manifest) => () => pack({
    wasm: `${build}/${wasm}`,
    manifest: new URL(`guests/${manifest}`, root),
    catalog: new URL("dev/page.catalog.json", root),
  });
  const launches = {
    "page-counter": guest("page_counter.wasm", "page-counter/manifest.json"),
    spin: guest("spin.wasm", "spin.json"),
    fill: guest("fill.wasm", "spin.json"),
  };

  function write(id, message) {
    const own = launched.get(id) ?? launched.set(id, new Map()).get(id);
    if (message.type === "launch") own.set(message.launch.manifest.id, message.launch);
    if (message.type === "stop") own.delete(message.coglet);
    runtimes.get(id).res.write(`data: ${JSON.stringify(message)}\n\n`);
  }
  /** Send to one user's tabs, or to one of them. */
  function send(user, message, only) {
    const ids = [...runtimes].filter(([id, r]) => r.user === user && (!only || id === only));
    for (const [id] of ids) write(id, message);
    return ids.length;
  }
  async function signOut(cookie, user) {
    users.delete(cookie);
    for (const [device, owner] of devices) {
      if (owner !== user) continue;
      revoked.add(device);
      await router.revoke(device);
      devices.delete(device);
    }
    for (const runtime of runtimes.values()) if (runtime.user === user) runtime.res.end();
  }

  const server = createServer(async (req, res) => {
    const url = new URL(req.url, "http://localhost");
    const json = (code, body) =>
      res.writeHead(code, { "content-type": "application/json" }).end(JSON.stringify(body));
    const body = async () => {
      const parts = [];
      for await (const part of req) parts.push(part);
      return JSON.parse(Buffer.concat(parts).toString() || "{}");
    };
    const route = `${req.method} ${url.pathname}`;
    // Pages on other origins may load the code and learn that nobody is signed
    // in. Browsers send the cookie, and so allow the rest, only from this site.
    if (/^\/(js\/|net\/|core\.wasm$|session$)/.test(url.pathname)) {
      res.setHeader("access-control-allow-origin", "*");
      res.setHeader("cache-control", "no-cache");
    } else if (req.headers.origin && new URL(req.headers.origin).host !== req.headers.host) {
      return json(403, { error: "same-origin only" });
    }
    const cookie = /(?:^|; )session=([0-9a-f]{64})/.exec(req.headers.cookie ?? "")?.[1];
    const user = users.get(cookie);
    try {
      const file = {
        "GET /": new URL("dev/demo.html", root),
        "GET /core.wasm": `${build}/core.wasm`,
      }[route] ?? (/^GET \/js\/[a-z-]+\.js$/.test(route) ? new URL(url.pathname.slice(1), root)
        : /^GET \/net\/coglet_browser_net(\.js|_bg\.wasm)$/.test(route) ? `${build}${url.pathname}` : null);
      if (file) {
        const type = url.pathname === "/" ? "html" : url.pathname.split(".").pop();
        return res.writeHead(200, { "content-type": TYPES[type] }).end(await readFile(file));
      }
      if (route === "POST /sign-in") {
        const secret = randomBytes(32).toString("hex");
        users.set(secret, String((await body()).user));
        res.setHeader("set-cookie", `session=${secret}; HttpOnly; SameSite=Strict; Path=/`);
        return json(200, {});
      }
      if (!user) return json(401, { error: "not signed in" });
      switch (route) {
        case "GET /session":
          return json(200, { user, router: router.router, relay: router.relay });
        case "POST /enroll": {
          const { device } = await body();
          // A device belongs to the first user who enrolls it.
          if (revoked.has(device) || (devices.get(device) ?? user) !== user) return json(403, { error: "not your device" });
          const invite = await router.invite(device);
          devices.set(device, user);
          return json(200, { invite });
        }
        case "POST /sign-out":
          await signOut(cookie, user);
          return json(200, {});
        case "GET /connect": {
          const id = url.searchParams.get("runtime");
          if ((runtimes.get(id)?.user ?? user) !== user) return json(403, { error: "not your runtime" });
          res.writeHead(200, { "content-type": "text/event-stream" }).write(": connected\n\n");
          runtimes.set(id, { res, user });
          req.on("close", () => runtimes.get(id)?.res === res && runtimes.delete(id));
          // A restarted runtime gets its coglets back, except those that hung.
          const ended = url.searchParams.get("ended").split(",");
          for (const [coglet, launch] of launched.get(id) ?? []) {
            if (!ended.includes(coglet)) write(id, { type: "launch", launch });
          }
          return;
        }
        case "POST /report": {
          const report = { ...await body(), user };
          reports.push(report);
          for (const watcher of watchers) watcher(report);
          return json(200, {});
        }
        case "POST /launch": {
          const { runtime, coglet } = await body();
          if (!Object.hasOwn(launches, coglet)) return json(404, { error: "no such coglet" });
          return json(200, { sent: send(user, { type: "launch", launch: launches[coglet]() }, runtime) });
        }
        case "POST /stop": {
          const { runtime, coglet } = await body();
          return json(200, { sent: send(user, { type: "stop", coglet }, runtime) });
        }
        default:
          return json(404, { error: "not found" });
      }
    } catch (error) {
      if (!res.headersSent) json(500, { error: String(error) });
    }
  });
  await new Promise((resolve) => server.listen(port, "127.0.0.1", resolve));
  return {
    url: `http://localhost:${server.address().port}`,
    reports, runtimes, devices, launches, send, router,
    watch: (fn) => (watchers.add(fn), () => watchers.delete(fn)),
    close: () => { server.closeAllConnections(); server.close(); router.close(); },
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { url, watch } = await serve({ port: 8787, build: fileURLToPath(new URL("build", root)) });
  watch(({ user, type, coglet, step, error }) =>
    console.log(user, type, coglet?.slice(0, 15) ?? "", step?.logs?.map((l) => l.message).join() ?? error ?? ""));
  console.log(`Open ${url}, sign in, then press Launch.`);
}

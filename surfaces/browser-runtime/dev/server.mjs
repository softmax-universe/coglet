// Development server: serves the runtime and launches coglets on open tabs.
// It stands in for a router. It has no authentication, so it binds to loopback.
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { pack } from "./pack.mjs";

const root = new URL("../", import.meta.url);
const TYPES = { js: "text/javascript", html: "text/html", wasm: "application/wasm" };

export function serve({ port = 0, build }) {
  const runtimes = new Map(); // runtime id -> SSE response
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

  function send(runtime, message) {
    const targets = runtime ? [runtimes.get(runtime)].filter(Boolean) : [...runtimes.values()];
    for (const target of targets) target.write(`data: ${JSON.stringify(message)}\n\n`);
    return targets.length;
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
    // Pages on other origins may load the runtime and report. Nothing else.
    const shared = /^\/(js\/|core\.wasm$|connect$|report$)/.test(url.pathname);
    if (shared) {
      res.setHeader("access-control-allow-origin", "*");
      res.setHeader("access-control-allow-headers", "content-type");
      res.setHeader("cache-control", "no-cache");
      if (req.method === "OPTIONS") return res.writeHead(204).end();
    } else if (req.headers.origin && new URL(req.headers.origin).host !== req.headers.host) {
      return json(403, { error: "operator routes are same-origin only" });
    }
    try {
      if (url.pathname === "/connect") {
        const id = url.searchParams.get("runtime");
        res.writeHead(200, { "content-type": "text/event-stream" }).write(": connected\n\n");
        runtimes.set(id, res);
        req.on("close", () => runtimes.get(id) === res && runtimes.delete(id));
        return;
      }
      if (url.pathname === "/report" && req.method === "POST") {
        const report = await body();
        reports.push(report);
        for (const watcher of watchers) watcher(report);
        return json(200, {});
      }
      if (url.pathname === "/runtimes") return json(200, [...runtimes.keys()]);
      if (url.pathname === "/launch" && req.method === "POST") {
        const { runtime, coglet } = await body();
        if (!Object.hasOwn(launches, coglet)) return json(404, { error: "no such coglet" });
        return json(200, { sent: send(runtime, { type: "launch", launch: launches[coglet]() }) });
      }
      if (url.pathname === "/stop" && req.method === "POST") {
        const { runtime, coglet } = await body();
        return json(200, { sent: send(runtime, { type: "stop", coglet }) });
      }
      const file = url.pathname === "/core.wasm" ? `${build}/core.wasm`
        : url.pathname === "/" ? new URL("dev/demo.html", root)
        : /^\/js\/[a-z-]+\.js$/.test(url.pathname) ? new URL(url.pathname.slice(1), root)
        : null;
      if (!file) return json(404, { error: "not found" });
      const type = url.pathname === "/" ? "html" : url.pathname.split(".").pop();
      res.writeHead(200, { "content-type": TYPES[type] }).end(await readFile(file));
    } catch (error) {
      json(500, { error: String(error) });
    }
  });
  return new Promise((resolve) => server.listen(port, "127.0.0.1", () => resolve({
    url: `http://localhost:${server.address().port}`,
    reports, runtimes, launches, send,
    watch: (fn) => (watchers.add(fn), () => watchers.delete(fn)),
    close: () => { server.closeAllConnections(); server.close(); },
  })));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { url, watch } = await serve({ port: 8787, build: fileURLToPath(new URL("build", root)) });
  watch(({ type, coglet, step, error }) =>
    console.log(type, coglet?.slice(0, 15) ?? "", step?.logs?.map((l) => l.message).join() ?? error ?? ""));
  console.log(`Open ${url}, then press Launch.`);
}

// Runs a real cogorad for development: `node dev/server.mjs COGORAD`. It treats
// everyone on this machine as one user, so it binds to loopback, and it stores
// the demo coglets. Everything is gone when it ends.
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

const root = new URL("../", import.meta.url);
export const USER = "dev";
const BUDGETS = {
  compute: 50_000_000, compute_mode: "wamr-2.4.3-fast-cumulative-v1", memory_pages: 256,
  wall_time_us: 1_000_000, max_events: 64, host_bytes: 1_048_576,
};

const freePort = () => new Promise((resolve) => {
  const server = createServer().listen(0, "127.0.0.1", () => {
    const { port } = server.address();
    server.close(() => resolve(port));
  });
});

export async function serve({ cogorad, port, log = "warn" }) {
  port ??= await freePort();
  const url = `http://127.0.0.1:${port}`;
  const dir = mkdtempSync(`${tmpdir()}/coglet-cogora-`);
  writeFileSync(`${dir}/key`, "5".repeat(64));
  const args = [
    "--bind", `127.0.0.1:${port}`, "--dev-insecure-local-user", USER,
    "--caos-repo", `${dir}/caos.git`, "--auth-db", `${dir}/auth.db`, "--auth-db-key-file", `${dir}/key`,
    "--runtime-web-dir", fileURLToPath(new URL("build/web", root)),
  ];
  let daemon;
  async function start() {
    daemon = spawn(cogorad, args, { stdio: "inherit", env: { ...process.env, RUST_LOG: log } });
    for (let tries = 0; !(await fetch(`${url}/healthz`).catch(() => null))?.ok; tries++) {
      if (tries > 200 || daemon.exitCode !== null) throw new Error("cogorad did not start");
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  }
  const stop = () => new Promise((resolve) => {
    daemon.once("exit", resolve);
    daemon.kill();
  });
  const close = () => stop().then(() => rmSync(dir, { recursive: true, force: true }));

  async function call(method, path, body) {
    const headers = body && { "content-type": "application/json" };
    const response = await fetch(url + path, { method, headers, body: body && JSON.stringify(body) });
    const text = await response.text();
    return { status: response.status, body: text && JSON.parse(text) };
  }
  /** Store a coglet that may send to everything of the user when Cogora runs it. */
  async function store(name, wasm, manifest, budgets = {}) {
    const path = `/user/${USER}/demo/${name}`;
    const { status, body } = await call("POST", "/v1/coglets", {
      path, wasm_b64: readFileSync(new URL(`build/${wasm}`, root)).toString("base64"),
      manifest: { version: "1.0", exclusive_outputs: [], ...manifest, budgets: { ...BUDGETS, ...budgets } },
      route_targets: [`/user/${USER}`],
    });
    if (status !== 201) throw new Error(`storing ${path}: ${status} ${JSON.stringify(body)}`);
    return path;
  }

  await start();
  const demos = JSON.parse(readFileSync(new URL("guests/manifests.json", root)));
  for (const [name, { wasm, ...manifest }] of Object.entries(demos)) await store(name, wasm, manifest);
  // The one that Cogora runs itself.
  const started = await call("POST", `/v1/coglets/user/${USER}/demo/echo:start`);
  if (started.status >= 300) throw new Error(`starting echo: ${JSON.stringify(started)}`);
  return { url, call, store, start, stop, close };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { url, close } = await serve({ cogorad: process.argv[2], port: 8787 });
  process.on("SIGINT", () => close().then(() => process.exit()));
  console.log(`Open ${url}/runtime/ in two tabs. Launch /user/${USER}/demo/page-counter or page-chat there.`);
  console.log(`Cogora itself runs /user/${USER}/demo/echo.`);
}

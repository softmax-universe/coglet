// Runs a real cogorad for development: `node dev/server.mjs COGORAD`. It treats
// everyone on this machine as one user, so it binds to loopback, and it stores
// the demo coglets. Everything is gone when it ends.
//
// Babybear answers if it gets a model: `node dev/server.mjs COGORAD COGORA_ADAPTER
// KEY_FILE`, with the path of a file that holds an OpenRouter API key.
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { connect, createServer } from "node:net";
import { tmpdir } from "node:os";
import { createServer as createTls } from "node:tls";
import { fileURLToPath } from "node:url";
import { caller, demos, store as storeAt, storeConnect } from "./store.mjs";

const root = new URL("../", import.meta.url);
export const USER = "dev";

const freePort = () => new Promise((resolve) => {
  const server = createServer().listen(0, "127.0.0.1", () => {
    const { port } = server.address();
    server.close(() => resolve(port));
  });
});

/** `chat` starts the chat adapter: `{ adapter, key, url, hear }`, its program, the file
 *  with the key, and the addresses of the model, of what turns speech into text and of what
 *  speaks (`speak`) if they are not OpenRouter's. With only `url` nothing hears or speaks. `accounts` is what
 *  stands in for softmax.com, and turns Softmax Connect on, at `publicUrl`. With `tls` that is
 *  https, with a certificate nobody knows: WebKit keeps `Secure` cookies only then. */
export async function serve({ cogorad, chat, accounts, tls, port, log = "warn" }) {
  port ??= await freePort();
  const publicPort = accounts && await freePort(), front = tls ? await freePort() : publicPort;
  const publicUrl = accounts && `http${tls ? "s" : ""}://127.0.0.1:${front}`;
  const url = `http://127.0.0.1:${port}`;
  const dir = mkdtempSync(`${tmpdir()}/coglet-cogora-`);
  writeFileSync(`${dir}/key`, "5".repeat(64));
  const args = [
    "--bind", `127.0.0.1:${port}`, "--dev-insecure-local-user", USER,
    "--caos-repo", `${dir}/caos.git`, "--auth-db", `${dir}/auth.db`, "--auth-db-key-file", `${dir}/key`,
    "--runtime-web-dir", fileURLToPath(new URL("build/web", root)),
    ...(accounts ? [
      "--connect-bind", `127.0.0.1:${publicPort}`, "--connect-url", publicUrl,
      "--connect-accounts-url", accounts, "--connect-templates", `/user/${USER}/connect`,
    ] : []),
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
  let model;
  const close = () => (model?.kill(), secure?.close(), stop()).then(() => rmSync(dir, { recursive: true, force: true }));

  const call = caller(url);
  /** Store a coglet that may send to everything of the user when Cogora runs it. */
  async function store(name, wasm, manifest, budgets) {
    const path = `/user/${USER}/demo/${name}`;
    await storeAt(call, path, { wasm, ...manifest }, { budgets, route_targets: [`/user/${USER}`] });
    return path;
  }

  let secure;
  if (tls) {
    execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=127.0.0.1",
      "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", `${dir}/tls.key`, "-out", `${dir}/tls.crt`], { stdio: "pipe" });
    secure = createTls({ key: readFileSync(`${dir}/tls.key`), cert: readFileSync(`${dir}/tls.crt`) }, (from) => {
      const to = connect(publicPort, "127.0.0.1");
      from.pipe(to).pipe(from);
      from.on("error", () => to.destroy()).on("close", () => to.destroy());
      to.on("error", () => from.destroy()).on("close", () => from.destroy());
    }).listen(front, "127.0.0.1");
  }
  await start();
  process.once("exit", () => { model?.kill(); daemon.kill(); }); // Also after an error.
  if (chat) {
    const catalog = JSON.parse(readFileSync(new URL("guests/cogent.catalog.json", root)));
    if (chat.hear || !chat.url) catalog.actions["chat.hear"] = { request: "payload_json" };
    if (chat.speak || !chat.url) for (const name of ["chat.follow", "chat.speak"]) catalog.actions[name] = { request: "payload_json" };
    const made = await call("POST", "/v1/adapters", { name: "Chat model", catalog: { adapter_id: "chat-model", ...catalog } });
    if (made.status !== 201) throw new Error(`registering the chat adapter: ${JSON.stringify(made)}`);
    writeFileSync(`${dir}/chat.token`, made.body.token, { mode: 0o600 });
    model = spawn(chat.adapter, [
      "chat", "--cogora-url", url.replace("http", "ws"), "--adapter-token-file", `${dir}/chat.token`,
      "--api-key-file", chat.key, ...(chat.url ? ["--model-url", chat.url] : []),
      ...(chat.hear ? ["--hear-url", chat.hear] : []),
      ...(chat.speak ? ["--speak-url", chat.speak] : []),
    ], { stdio: "inherit", env: { ...process.env, RUST_LOG: log } });
  }
  for (const [name, { wasm, ...manifest }] of Object.entries(demos)) await store(name, wasm, manifest);
  if (accounts) await storeConnect(call, `/user/${USER}/connect`, "chat-model", "chat-model");
  // Those that Cogora runs itself.
  for (const name of ["echo", "cogent"]) {
    const started = await call("POST", `/v1/coglets/user/${USER}/demo/${name}:start`);
    if (started.status >= 300) throw new Error(`starting ${name}: ${JSON.stringify(started)}`);
  }
  return { url, publicUrl, call, store, start, stop, close };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [cogorad, adapter, key] = process.argv.slice(2);
  const { url, close } = await serve({ cogorad, chat: adapter && { adapter, key }, port: 8787 });
  process.on("SIGINT", () => close().then(() => process.exit()));
  console.log(`Open ${url}/runtime/ in two tabs. Launch /user/${USER}/demo/page-counter or page-chat there.`);
  if (!adapter) console.log("Babybear has no model, so it only makes faces.");
  console.log(`Babybear with a cogent: ${url}/runtime/try.html?cogent=demo/cogent`);
  console.log(`Cogora itself runs /user/${USER}/demo/echo.`);
}

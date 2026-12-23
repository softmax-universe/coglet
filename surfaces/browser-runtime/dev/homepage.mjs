// Babybear on Softmax's home page, on this computer only:
//
//   COGORA_URL=… COGORA_TOKEN_COMMAND=… node dev/homepage.mjs [PORT]
//
// It serves the live https://softmax.com/home with the bear of ./build/web in the corner,
// and passes /v1/ on to Cogora. The command prints a token for it, and runs again when
// the last one is ten minutes old. The bear talks to `cogent` below the user's path.
//
// Whoever may use this server acts as that user. So it binds to loopback, and refuses
// what other web pages open on this computer send to it.
import { exec, execFile } from "node:child_process";
import { readFile } from "node:fs/promises";
import { createServer, request as http } from "node:http";
import { request as https } from "node:https";
import { extname } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const TYPES = { ".js": "text/javascript", ".html": "text/html; charset=utf-8", ".wasm": "application/wasm" };
/** The page's scripts reach nothing but this server, so they count no visits. */
const POLICY = "default-src 'self' 'unsafe-inline' 'wasm-unsafe-eval' data: blob:; img-src * data: blob:; media-src * blob:; font-src * data:; frame-ancestors 'none'";
/** Leaves the page as its own scripts expect it, and puts the bear outside the body. */
const BEAR = `<script>document.currentScript.remove(); (async () => {
  const bear = document.createElement("coglet-babybear");
  // The Softmax extension does not talk to this address, so this server says whether the app runs.
  const port = () => ({ onDisconnect: { addListener() {} }, onMessage: { addListener(tell) {
    const ask = () => fetch("/softmax-app").then((r) => r.json()).then(tell).catch(() => {});
    ask(); setInterval(ask, 2000);
  } } });
  Object.defineProperty(globalThis.chrome ??= {}, "runtime", { value: { connect: port }, configurable: true });
  for (const [name, value] of [["floating", ""], ["hidden", ""], ["cogent", "cogent"]]) bear.setAttribute(name, value);
  const show = () => { if (!bear.isConnected) document.documentElement.append(bear); };
  if (document.readyState !== "complete") await new Promise((done) => addEventListener("load", done, { once: true }));
  await import("/runtime/js/babybear.js");
  show();
  new MutationObserver(show).observe(document, { childList: true, subtree: true });
})();</script>`;

/** Whether the Softmax app runs on this Mac. */
const softmaxApp = () => promisify(execFile)("pgrep", ["-x", "Softmax"]).then(() => true, () => false);

/** `token` returns a token for `cogora`. */
export function homepage({ cogora, token, appRuns = softmaxApp, site = "https://softmax.com", web = new URL("../build/web/", import.meta.url) }) {
  const server = createServer();
  /** A path here is one path there. One with `//` in front would name another host. */
  const target = (path, base) => {
    const url = new URL(path, base);
    if (url.origin !== new URL(base).origin) throw new Error("this is another host's");
    return url;
  };
  const ours = ({ headers, url }) => {
    if (!/^\/(?!\/)/.test(url) || /[\\]|\/\//.test(url.split("?")[0])) return false;
    const { port } = server.address();
    const host = [`127.0.0.1:${port}`, `localhost:${port}`].find((name) => name === headers.host);
    // A link elsewhere may open the home page, in a tab of its own.
    const opened = headers["sec-fetch-dest"] === "document" && ["/", "/home"].includes(url);
    return host && (headers.origin ?? `http://${host}`) === `http://${host}`
      && (opened || !["cross-site", "same-site"].includes(headers["sec-fetch-site"]));
  };
  async function forward(incoming) {
    const url = target(incoming.url, cogora);
    const headers = { ...incoming.headers, host: url.host, authorization: `Bearer ${await token()}` };
    delete headers.cookie;
    if (headers.origin) headers.origin = url.origin;
    return (url.protocol === "https:" ? https : http)(url, { method: incoming.method, headers });
  }
  async function answer(incoming, response) {
    if (!ours(incoming)) return response.writeHead(403).end();
    const { pathname, search } = new URL(incoming.url, "http://localhost");
    if (pathname.startsWith("/v1/")) {
      const outgoing = await forward(incoming);
      outgoing.on("response", (back) => { response.writeHead(back.statusCode, back.headers); back.pipe(response); });
      outgoing.on("error", () => response.destroy());
      return void incoming.pipe(outgoing);
    }
    if (pathname === "/softmax-app") {
      return response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" })
        .end(JSON.stringify({ running: await appRuns() }));
    }
    // What the site says to a visitor without an account.
    if (pathname === "/api/auth/session") {
      return response.writeHead(401, { "content-type": "application/json" }).end('{"error":"unauthorized"}');
    }
    if (!["GET", "HEAD"].includes(incoming.method)) return response.writeHead(405).end();
    if (pathname.startsWith("/runtime/")) {
      const file = new URL(`.${pathname.slice("/runtime".length)}`, web), type = TYPES[extname(file.pathname)];
      const body = type && file.href.startsWith(web.href) && await readFile(file).catch(() => undefined);
      if (!body) return response.writeHead(404).end();
      return response.writeHead(200, { "content-type": type, "cache-control": "no-cache" }).end(body);
    }
    // As the site does. The page is built for this path.
    if (pathname === "/") return response.writeHead(302, { location: `/home${search}` }).end();
    const back = await fetch(target(pathname + search, site), {
      redirect: "manual", // It could lead to another host, whose page would act as ours.
      headers: { accept: incoming.headers.accept ?? "*/*" },
    });
    if (back.status >= 300 && back.status < 400) {
      const to = new URL(back.headers.get("location") ?? "/", new URL(pathname, site));
      if (to.origin !== new URL(site).origin || to.pathname.startsWith("//")) return response.writeHead(502).end();
      return response.writeHead(back.status, { location: to.pathname + to.search }).end();
    }
    const type = back.headers.get("content-type") ?? "application/octet-stream";
    let body = Buffer.from(await back.arrayBuffer());
    if (type.startsWith("text/html")) body = body.toString().replace(/<\/body>(?![\s\S]*<\/body>)/, () => `${BEAR}</body>`);
    response.writeHead(back.status, { "content-type": type, "cache-control": "no-cache", "content-security-policy": POLICY }).end(body);
  }
  server.on("request", (incoming, response) => answer(incoming, response).catch((error) => {
    console.error(`${incoming.url}: ${error.message}`);
    if (response.headersSent) response.destroy(); else response.writeHead(502).end();
  }));
  server.on("upgrade", async (incoming, socket, head) => {
    socket.on("error", () => {});
    if (!incoming.headers.origin || !ours(incoming) || !incoming.url.startsWith("/v1/")) return socket.end("HTTP/1.1 403 Forbidden\r\n\r\n");
    const outgoing = await forward(incoming).catch(() => undefined);
    if (!outgoing) return socket.destroy();
    outgoing.on("upgrade", (back, other, rest) => {
      const lines = back.rawHeaders.map((part, i) => i % 2 ? `${part}\r\n` : `${part}: `).join("");
      socket.write(`HTTP/1.1 101 Switching Protocols\r\n${lines}\r\n`);
      socket.write(rest); other.write(head);
      other.pipe(socket).pipe(other);
      other.on("error", () => socket.destroy()); socket.on("close", () => other.destroy());
    });
    outgoing.on("response", ({ statusCode }) => socket.end(`HTTP/1.1 ${statusCode} Refused\r\n\r\n`));
    outgoing.on("error", () => socket.destroy());
    outgoing.end();
  });
  return server;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { COGORA_URL, COGORA_TOKEN_COMMAND } = process.env;
  if (!COGORA_URL || !COGORA_TOKEN_COMMAND) throw new Error("set COGORA_URL and COGORA_TOKEN_COMMAND");
  let last = { at: -Infinity };
  const token = () => {
    if (performance.now() - last.at > 600_000) {
      const mine = last = { at: performance.now() };
      mine.token = promisify(exec)(COGORA_TOKEN_COMMAND).then(({ stdout }) => stdout.trim());
      mine.token.catch(() => { if (last === mine) last = { at: -Infinity }; });
    }
    return last.token;
  };
  const server = homepage({ cogora: COGORA_URL, token }).listen(Number(process.argv[2] ?? 8788), "127.0.0.1", () =>
    console.log(`Open http://localhost:${server.address().port}/`));
}

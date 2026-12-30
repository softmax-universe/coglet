// The browser runtime. One Worker hosts many coglets and holds the connection
// to Cogora, so a busy page cannot stall them and page code never touches their
// state. Everything here lasts as long as that connection.
import { loadCore } from "./core.js";
import { openSocket, openStream, signedOut } from "./link.js";
import { hex } from "./wasi.js";
import { startupBuffer } from "./startup-buffer.js";
import { appClaim } from "./app-claim.js";

const asked = new URL(self.location.href).searchParams;
const COGORA = new URL(asked.get("cogora") ?? "/", import.meta.url);
/** An extension's page. It may not run code from a server, so only its own copies run. */
const ELSEWHERE = COGORA.origin !== self.location.origin;
const open = ELSEWHERE ? openStream : openSocket;
const LONGEST_WAIT = 30_000; // Between two tries to connect.
const CHECK_AGAIN = 3000;
const LONGEST_TIMER = 2 ** 31 - 1; // A longer one would fire at once.

const coglets = new Map(); // id -> {wall, subscriptions, timer}
const waiting = new Map(); // page action id -> coglet id
let core, send;
let runtime; // The id here, while Cogora knows it.
let pageReady = false, pageFeature = false, pageAnnounced = false, pageSession;
function announcePage() {
  if (!runtime || !pageReady || !pageFeature || pageAnnounced) return;
  pageAnnounced = true;
  send({ type: "page_reporting_ready" });
}
function endPage() {
  pageSession = undefined;
  post({ type: "page-reporting" });
}
let checked = -Infinity; // When that was last looked up.
let journals; // The core's folder for them.

const now = () => Math.floor((performance.timeOrigin + performance.now()) * 1000);
const post = (message) => self.postMessage(message);
const status = (event, detail = {}) => post({ type: "status", event, ...detail });

function launch({ coglet_id: id, path, launch }) {
  journals ??= core.wasi.folder("journals");
  // The core makes the journal, goes on in new ones and deletes them.
  const wal = `${journals}/${id.replace(/^coglet:/, "")}.wal`;
  core.command({ op: "open", coglet: id, wal, launch });
  const { budgets, subscriptions } = launch.manifest;
  coglets.set(id, { wall: budgets.wall_time_us, subscriptions });
  status("launched", { coglet: id, path });
}

function stop(id) {
  const coglet = coglets.get(id);
  if (!coglet) return;
  clearTimeout(coglet.timer);
  coglets.delete(id);
  for (const [action, owner] of waiting) if (owner === id) waiting.delete(action);
  core.command({ op: "close", coglet: id });
}

/** Run steps until the queue is empty. Reports each before anything else. */
function run(id) {
  while (coglets.has(id)) {
    const coglet = coglets.get(id);
    // The page ends this Worker if a step overruns. Fuel makes that rare.
    post({ type: "step-begin", coglet: id, wall: coglet.wall });
    let result;
    try {
      result = core.command({ op: "step", coglet: id, now: now() });
    } catch (error) {
      send({ type: "stepped", coglet_id: id, fault: error.message });
      status("fault", { coglet: id, error: error.message });
      return stop(id);
    } finally {
      post({ type: "step-end" });
    }
    const { step, actions, next_timer } = result;
    clearTimeout(coglet.timer);
    if (next_timer != null) {
      const wait = Math.max(0, (next_timer - now()) / 1000) + 1;
      coglet.timer = setTimeout(() => run(id), Math.min(wait, LONGEST_TIMER));
    }
    if (step) {
      const compute = step.usage.compute;
      if (step.status !== "committed") {
        const fault = step.failure?.error?.message ?? step.status;
        send({ type: "stepped", coglet_id: id, compute, fault });
        status("fault", { coglet: id, step, error: fault });
        return stop(id);
      }
      const remote = actions.filter((a) => !a.capability.startsWith("page."));
      send({
        type: "stepped", coglet_id: id, compute,
        actions: remote.map(({ id, capability, args, correlation_id }) => ({ id, capability, args, correlation_id })),
      });
      status("step", { coglet: id, step });
    }
    for (const action of actions) {
      if (!action.capability.startsWith("page.")) continue;
      waiting.set(action.id, id);
      post({ type: "action", action });
    }
    if (!step) return;
  }
}

/** What Cogora can ask for. A throw becomes the call's error. */
const calls = {
  launch,
  step({ coglet_id: id, input: { event, outcome } }) {
    if (!coglets.has(id)) throw new Error("the coglet does not run here");
    if (event) core.command({ op: "deliver", coglet: id, now: now(), ...event });
    else core.command({ op: "outcome", coglet: id, now: now(), outcome });
    run(id);
  },
  stop({ coglet_id: id }) {
    stop(id);
    status("stopped", { coglet: id });
  },
};

const fromCogora = {
  registered({ runtime_id, path, owner, features }) {
    runtime = runtime_id;
    pageFeature = features?.includes("page-listener-v1") === true;
    announcePage();
    status("connected", { runtime, path, owner });
  },
  page_reporting({ session }) {
    if (!runtime || !pageAnnounced) return;
    pageSession = typeof session === "string" && session.length > 0 && session.length <= 128 ? session : undefined;
    post({ type: "page-reporting", session: pageSession });
  },
  error: ({ message, code }) => status("refused", { error: message, code }),
  call({ call, op, ...request }) {
    try {
      if (!Object.hasOwn(calls, op)) throw new Error(`unknown call ${op}`);
      calls[op](request);
      send({ type: "reply", call, ok: {} });
    } catch (error) {
      const code = error.message.startsWith("not_packaged:") ? "not_packaged" : "refused";
      status("refused", { coglet: request.coglet_id, error: error.message, code });
      send({ type: "reply", call, error: error.message });
    }
  },
};

const fromPage = {
  "page-ready"() { pageReady = true; announcePage(); },
  page({ session, page }) {
    if (runtime && pageAnnounced && pageSession && session === pageSession) {
      send({ ...page, type: "page", session });
    }
  },
  event({ kind, payload }) {
    const correlation_id = crypto.randomUUID().replaceAll("-", "");
    for (const [id, { subscriptions }] of [...coglets]) {
      if (!subscriptions.includes(kind)) continue;
      try {
        core.command({ op: "deliver", coglet: id, kind, payload, correlation_id, now: now() });
      } catch (error) {
        status("refused", { coglet: id, error: error.message });
        continue;
      }
      run(id);
    }
  },
  outcome({ outcome }) {
    const id = waiting.get(outcome.id);
    if (!waiting.delete(outcome.id)) return;
    core.command({ op: "outcome", coglet: id, outcome, now: now() });
    run(id);
  },
  /** A computer that slept, or that is on another network now, can go on for minutes with a
   *  connection that Cogora gave up. Nothing says so, and what is sent is gone. */
  async check() {
    const mine = send, id = runtime;
    if (!id || performance.now() - checked < CHECK_AGAIN) return;
    checked = performance.now();
    const response = await fetch(new URL("/v1/runtimes", COGORA), { cache: "no-store", credentials: "include", redirect: "manual" });
    if (!response.ok) return;
    const { runtimes } = await response.json();
    if (send === mine && !runtimes.some(({ runtime_id }) => runtime_id === id)) mine.end();
  },
  renew() { if (runtime) send.end(); },
  command({ request, reply }) {
    try {
      post({ type: "reply", reply, ok: core.command({ now: now(), ...request }) });
    } catch (error) {
      post({ type: "reply", reply, error: error.message });
    }
  },
};

/** One connection, from register to close. Resolves to whether it registered, and why it ended. */
function connection() {
  return new Promise((resolve) => {
    let registered = false, active = true;
    const register = { type: "register", compute_mode: "browser-block-fuel-v1", namespaces: ["page"] };
    if (asked.has("app_claim")) register.app_claim = appClaim(JSON.parse(asked.get("app_claim")));
    send = open(COGORA, register, {
      frame(message) {
        if (!active) return;
        registered ||= message.type === "registered";
        fromCogora[message.type]?.(message);
      },
      closed(reason) {
        if (!active) return;
        active = false;
        endPage();
        pageFeature = pageAnnounced = false;
        runtime = undefined;
        checked = -Infinity;
        // Cogora has forgotten these coglets, so nobody could reach them.
        for (const id of [...coglets.keys()]) stop(id);
        status("disconnected", { reason });
        resolve({ registered, reason });
      },
    });
  });
}

/** A failed WebSocket does not say why, so ask over HTTP. */
async function signedIn() {
  const options = { redirect: "manual", cache: "no-store", credentials: "include" };
  const response = await fetch(new URL("/v1/runtimes", COGORA), options);
  return !signedOut(response);
}

/** Reads the coglets that the page has with it, and has the core run nothing else. */
async function onlyPackaged() {
  const wasm = await Promise.all(asked.getAll("coglet").map(async (name) => {
    const url = new URL(name, self.location.origin);
    if (url.origin !== self.location.origin) throw new Error(`${name} is not in this package`);
    const response = await fetch(url, { redirect: "error" });
    if (!response.ok) throw new Error(`${name} is not in this package`);
    return hex(new Uint8Array(await response.arrayBuffer()));
  }));
  core.command({ op: "packaged", wasm });
}

/** Between two tries to reach Cogora. */
const pause = (wait) => new Promise((resolve) => setTimeout(resolve, wait * (0.5 + Math.random() / 2)));
const longer = (wait) => Math.min(2 * wait, LONGEST_WAIT);

/** Whether what a server answered for the core is the same however often it is asked. */
const final = ({ ok, status: code, headers }) => ok
  ? headers.get("content-type")?.toLowerCase() !== "application/wasm" // compileStreaming takes no other.
  : code < 500 && code !== 408 && code !== 429;

/** Fetches and compiles the core, again and again while that may go better later.
 *  Resolves to nothing if nobody is signed in. */
async function compileCore() {
  const url = new URL("../core.wasm", import.meta.url);
  for (let wait = 1000; ; wait = longer(wait)) {
    let response;
    try {
      response = await fetch(url);
      if (response.ok) return await WebAssembly.compileStreaming(response);
      throw new Error(`HTTP ${response.status}`);
    } catch (error) {
      // An extension's copy is in its package, so no server or network is to blame.
      if (ELSEWHERE || error instanceof WebAssembly.CompileError || (response && final(response))) throw error;
      console.warn(`The coglet runtime waits for core.wasm and tries again: ${error}`);
    }
    // A sign-in page of another host fails like a lost network.
    if (!await signedIn().catch(() => true)) return;
    await pause(wait);
  }
}

async function start() {
  const early = startupBuffer(post);
  self.onmessage = early.receive;
  try {
    const module = await compileCore();
    if (!module) {
      self.onmessage = early.close("runtime startup signed out");
      return status("signed-out");
    }
    core = await loadCore(module, (error) => post({ type: "broken", error: String(error) }));
    if (ELSEWHERE) await onlyPackaged();
  } catch (error) {
    self.onmessage = early.close(`runtime startup failed: ${String(error)}`);
    throw error;
  }
  const deliver = (data) => fromPage[data.type]?.(data)?.catch(() => {});
  self.onmessage = ({ data }) => deliver(data);
  early.drain(deliver);
  for (let wait = 1000; ; wait = longer(wait)) {
    const { registered, reason } = await connection();
    if (reason === "signed-out") return status("signed-out");
    if (registered) wait = 1000;
    else if (!await signedIn().catch(() => true)) return status("signed-out");
    await pause(wait);
  }
}
start().catch((error) => status("failed", { error: String(error) }));

// The browser runtime. One Worker hosts many coglets and holds the connection
// to Cogora, so a busy page cannot stall them and page code never touches their
// state. Everything here lasts as long as that connection.
import { loadCore } from "./core.js";
import { openSocket, openStream, signedOut } from "./link.js";
import { hex } from "./wasi.js";
import { startupBuffer } from "./startup-buffer.js";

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
// Whether the page shows, told only for a page with an adapter, and only to a Cogora that
// says it takes this: an older one closes the connection for a frame it does not know.
let adapterFeature = false, focusFeature = false, pageVisible, pageFocused = false, pageBrowser;
function tellVisibility() {
  if (runtime && (adapterFeature || focusFeature) && pageVisible !== undefined) {
    send({ type: "page_visibility", visible: pageVisible,
      ...(focusFeature ? { focused: pageVisible && pageFocused, ...(pageBrowser ? { browser: pageBrowser } : {}) } : {}) });
  }
}
function announcePage() {
  if (!runtime || !pageReady || !pageFeature || pageAnnounced) return;
  pageAnnounced = true;
  send({ type: "page_reporting_ready" });
}
function endPage() {
  pageSession = undefined;
  post({ type: "page-reporting" });
}
// Active-face arbitration v1 (spec/active-face-arbitration.md). Only a page that asked
// for it takes part: a page without pixels must never hold the lease.
const FACE = "face-arbitration-v1";
const BINDING = "0".repeat(32); // No computer is enrolled yet, so this names none.
const POLL = 4000, REPLY = 5000, LEASE = 15_000;
let faceKind; // "web" or "extension", while the page wants to take part
let faceFeature = false;
let face; // This connection's one participation: undefined before it, null after it.
let faceShown; // what the page was last told
let faceLeft = false; // An explicit leave retired this connection's participation.

/** `theirs` is false wherever Cogora does not arbitrate, and undefined while it has no winner. */
function showFace(active, theirs, winner_kind = null) {
  const state = { active, theirs, winner_kind };
  if (faceShown === (faceShown = JSON.stringify(state))) return;
  post({ type: "face", state });
}
function joinFace() {
  if (!runtime || !faceKind) return;
  if (!faceFeature || face === null) return showFace(false, false);
  if (face) return;
  face = { request: 0, revision: 0 };
  face.timer = setTimeout(loseFace, REPLY);
  send({ type: "face_join", peer_key: BINDING, face_kind: faceKind });
  showFace(false, undefined);
}
function endFace() {
  clearTimeout(face?.timer);
  clearTimeout(face?.expiry);
  if (face) face = null;
  if (faceShown !== undefined) showFace(false, false); // A page that never asked hears nothing.
}
/** Cogora did not answer in time. Its generation must not be used again, so neither
 *  may the connection. */
function loseFace() {
  endFace();
  send.end();
}
/** By the clock that stands still and the one that does not while a computer sleeps. */
const since = ({ at, wall }) => Math.max(performance.now() - at, Date.now() - wall);
function pollFace() {
  // It slept: Cogora retired this one, and would close the connection for the poll.
  if (face.polled && since(face.polled) >= LEASE) return loseFace();
  face.polled = { at: performance.now(), wall: Date.now(), request: ++face.request };
  face.timer = setTimeout(loseFace, REPLY);
  send({ type: "face_poll", generation: face.generation, request: face.request });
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
  let audit = false;
  try {
    const hex = launch.files["/code/settings.json"];
    if (typeof hex === "string" && hex.length <= 32768 && /^(?:[0-9a-f]{2})+$/i.test(hex)) {
      const settings = JSON.parse(new TextDecoder().decode(Uint8Array.from(hex.match(/../g), b => parseInt(b, 16))));
      audit = typeof settings.cogent === "string";
    }
  } catch { /* An unconfigured face cannot report. */ }
  coglets.set(id, { wall: budgets.wall_time_us, subscriptions, audit });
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
    adapterFeature = features?.includes("page-adapter-v1") === true;
    focusFeature = features?.includes("page-focus-v1") === true;
    tellVisibility();
    faceFeature = features?.includes(FACE) === true;
    // Before "connected", so that no bear shows before it is known whose turn it is.
    joinFace();
    status("connected", { runtime, path, owner, features: Array.isArray(features) ? features : [] });
  },
  face_joined({ generation }) {
    if (face === null) return send({ type: "face_leave", generation }); // It left meanwhile.
    if (!face || face.generation || !/^[0-9a-f]{32}$/.test(generation)) return;
    face.generation = generation;
    clearTimeout(face.timer);
    pollFace();
  },
  face_refused: () => { if (face) endFace(); },
  face_state(message) {
    const { generation, request, revision, winner_generation, winner_kind, lease_ms } = message;
    const fields = ["type", "generation", "request", "revision", "winner_generation", "winner_kind", "lease_ms"];
    const validGeneration = (value) => typeof value === "string" && /^[0-9a-f]{32}$/.test(value);
    const positive = (value) => Number.isSafeInteger(value) && value > 0;
    if (Object.keys(message).length !== fields.length || !fields.every(key => Object.hasOwn(message, key)) ||
        !validGeneration(generation) || !positive(request) || !positive(revision) ||
        (winner_generation !== null && !validGeneration(winner_generation)) ||
        (winner_kind !== null && !["mac_app", "extension", "web"].includes(winner_kind))) return;
    const polled = face?.polled;
    if (!polled || polled.answered || generation !== face.generation || request !== polled.request) return;
    const mine = winner_generation === generation;
    if (revision < face.revision || (winner_generation === null) !== (winner_kind === null) ||
        lease_ms !== (mine ? LEASE : 0)) return;
    polled.answered = true;
    face.revision = revision;
    clearTimeout(face.timer);
    clearTimeout(face.expiry);
    // The lease counts from when the poll was sent, not from when this arrived.
    const left = mine ? LEASE - since(polled) : 0;
    if (left > 0) face.expiry = setTimeout(showFace, left, false, true);
    showFace(left > 0, left > 0 ? false : winner_kind === null ? undefined : true, winner_kind);
    face.timer = setTimeout(pollFace, Math.max(0, POLL - since(polled)));
  },
  appearance({ avatar, colors, outfit, explicit, revision }) {
    post({ type: "appearance", appearance: { avatar, colors, outfit: outfit ?? null, explicit, revision } });
  },
  /** The account's settings or diary were written, here or elsewhere. */
  connect_changed({ kind, revision }) { post({ type: "connect_changed", kind, revision }); },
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

function pageEvent(kind, payload, only) {
    let admitted = false;
    const correlation_id = crypto.randomUUID().replaceAll("-", "");
    for (const [id, { subscriptions }] of [...coglets]) {
      if ((only && id !== only) || !subscriptions.includes(kind)) continue;
      try {
        core.command({ op: "deliver", coglet: id, kind, payload, correlation_id, now: now() });
      } catch (error) {
        status("refused", { coglet: id, error: error.message });
        continue;
      }
      admitted = true;
      run(id);
    }
    return admitted;
}

const fromPage = {
  "face-join"({ kind }) {
    faceKind = kind;
    faceShown = undefined; // The page waits to be told.
    // One join per connection, and a retired generation cannot return. Renew only
    // for an explicit leave, not a refusal: that still uses the local fallback.
    if (runtime && faceLeft) return send.end();
    joinFace();
  },
  "face-leave"() {
    faceKind = undefined;
    faceLeft ||= Boolean(face);
    if (face?.generation) send({ type: "face_leave", generation: face.generation });
    endFace();
  },
  "page-ready"() { pageReady = true; announcePage(); },
  "page-visibility"({ visible, focused, browser }) {
    pageVisible = visible === true;
    pageFocused = focused === true;
    pageBrowser = ["safari", "firefox", "chrome", "edge", "other"].includes(browser) ? browser : undefined;
    tellVisibility();
  },
  page({ session, page }) {
    if (runtime && pageAnnounced && pageSession && session === pageSession) {
      send({ ...page, type: "page", session });
    }
  },
  event({ kind, payload }) {
    if (kind === "page.submit" && payload?.target === "babybear-audit") return;
    pageEvent(kind, payload);
  },
  async "audit-report"({ text, reply }) {
    const mine = send, id = runtime;
    try {
      if (ELSEWHERE || !id || typeof text !== "string" || new TextEncoder().encode(text).length > 4096) throw new Error("account face required");
      const response = await fetch(new URL("/v1/connect", COGORA), { credentials: "include", cache: "no-store", redirect: "error" });
      if (!response.ok || (await response.json()).state !== "account" || mine !== send || id !== runtime) throw new Error("account face required");
      const eligible = [...coglets].filter(([, c]) => c.audit && c.subscriptions.includes("page.submit"));
      if (eligible.length !== 1) throw new Error("one configured face required");
      if (!pageEvent("page.submit", { target: "babybear-audit", text }, eligible[0][0])) throw new Error("face delivery refused");
      post({ type: "reply", reply, ok: { admitted: true } });
    } catch { post({ type: "reply", reply, error: "audit control not admitted" }); }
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
      if (request.op === "deliver" && request.kind === "page.submit" && request.payload?.target === "babybear-audit") throw new Error("reserved control");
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
        endFace();
        face = undefined;
        faceLeft = false;
        faceFeature = false;
        adapterFeature = focusFeature = false;
        pageVisible = undefined;
        pageFocused = false;
        pageBrowser = undefined;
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

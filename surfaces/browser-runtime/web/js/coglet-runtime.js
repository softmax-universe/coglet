// The one file a page of Cogora's host includes:
//
//   <script type="module" src="/runtime/js/coglet-runtime.js"></script>
//
// It starts a Worker, registers it with Cogora as a runtime of the signed-in
// user, and acts as the page's adapter. A coglet can reach only elements that
// the page marked:
//
//   <button data-coglet-click="add">    sends page.click {target: "add"}
//   <form data-coglet-submit="say">     sends page.submit {target: "say", text},
//                                       with the value of its first field
//   <p data-coglet-output="chat">       accepts page.render {target: "chat", text}
//
// A top-level page of Cogora's own origin can also give an adapter to `registerPageAdapter`,
// which then answers page.describe and page.act.
//
// A page of the Softmax extension has a copy of these files and names Cogora:
//
//   <meta name="cogora" content="https://cogora.nexus.softmax.com">
//   <meta name="coglets" content="babybear.wasm">
//
// The second one lists the coglets in its package. Cogora can launch nothing else there.
const named = document.querySelector("meta[name=cogora]")?.content;
/** Where Cogora is. */
export const cogora = new URL(named ?? "/", import.meta.url);

const listeners = new Set();
const replies = new Map();
let nextReply = 0;
let worker, overrun, connected; // the event, while it is true
let retry, wait = 1000; // Until a Worker that did not load is started again.
let presence, loading; // page-presence.js, once this page reports
const NO_FACE = { active: false, theirs: false, winner_kind: null };
const UNKNOWN_FACE = { active: false, theirs: undefined, winner_kind: null };
const FACE_PATIENCE = 5000; // Without an answer by then the page goes by what it knows itself.
const faces = new Set();
const appearances = new Set();
const changes = new Set();
let faceKind, face = NO_FACE, facePatience;
let focusTimer;
let adapter; // what `registerPageAdapter` was given
// As `core/src/page.catalog.json`. The core refuses a longer answer, and the coglet would
// never hear of the action again.
const MOST_DESCRIBED = 12 * 1024, MOST_PAYLOAD = 16 * 1024;

function run() {
  const url = new URL("./worker.js", import.meta.url);
  if (named) url.searchParams.set("cogora", named);
  const packaged = document.querySelector("meta[name=coglets]")?.content.split(/\s+/).filter(Boolean) ?? [];
  for (const name of packaged) url.searchParams.append("coglet", new URL(name, document.baseURI));
  const mine = worker = new Worker(url, { type: "module", name: "coglet-runtime" });
  if (faceKind) mine.postMessage({ type: "face-join", kind: faceKind });
  if (adapter) tellVisibility();
  mine.onmessage = ({ data }) => {
    wait = 1000;
    if (mine === worker) handlers[data.type]?.(data);
  };
  mine.onerror = (event) => {
    // An ErrorEvent is an error that a running Worker did not catch. A Worker
    // whose script, or one that it imports, cannot be fetched fires a plain Event.
    if (event instanceof ErrorEvent || mine !== worker) return;
    console.warn("The coglet runtime could not load its Worker and tries again");
    mine.terminate();
    retry = setTimeout(() => {
      forget("the runtime did not load");
      run();
    }, wait * (0.5 + Math.random() / 2));
    wait = Math.min(2 * wait, 30_000);
  };
}

/** What was asked of a Worker that is gone gets no answer. */
function forget(why) {
  for (const { reject } of replies.values()) reject(new Error(why));
  replies.clear();
}

/** The only way to stop Wasm from outside. It ends the connection and with it
 *  every coglet here. The new Worker registers as a new runtime. */
function restart(detail) {
  clearInterval(focusTimer);
  clearTimeout(overrun);
  clearTimeout(retry);
  wait = 1000;
  pageReporting();
  worker.terminate();
  forget("the runtime restarted");
  tellFace(NO_FACE);
  notify({ event: "terminated", ...detail });
  run();
}

function notify(event) {
  if (event.event === "connected") connected = event;
  else if (event.event === "disconnected" || event.event === "terminated") connected = undefined;
  for (const listener of [...listeners]) listener(event);
}

function render({ target, text }) {
  if (target === "babybear-audit") {
    try { notify({ event: "audit-report", status: JSON.parse(text) }); }
    catch { return failed("invalid_argument", "invalid audit status"); }
    return { status: "succeeded", result: {} };
  }
  const element = [...document.querySelectorAll("[data-coglet-output]")]
    .find((e) => e.dataset.cogletOutput === target);
  if (!element) return { status: "failed", error: { code: "not_found", message: "no such output", retryable: false } };
  element.textContent = text; // Never HTML: coglet output is not page code.
  return { status: "succeeded", result: {} };
}

function failed(code, message) {
  return { status: "failed", error: { code, message, retryable: false } };
}

/** `page.describe` and `page.act`, by the page's adapter. It does not throw. */
async function adapt({ capability, args }) {
  if (!adapter) return failed("unavailable", "this page has no adapter");
  const bytes = (text) => new TextEncoder().encode(text);
  try {
    if (capability === "page.describe") {
      const { text } = await adapter.describe();
      if (typeof text !== "string") return failed("internal", "the adapter gave no text");
      // Cut at a whole character.
      const whole = bytes(text.toWellFormed()).slice(0, MOST_DESCRIBED);
      return { status: "succeeded", result: { text: new TextDecoder().decode(whole, { stream: true }) } };
    }
    // Hidden, not unfocused: somebody who types in another app can still watch this page.
    if (document.hidden) return failed("unavailable", "the page is hidden");
    if (bytes(args.payload_json).length > MOST_PAYLOAD) return failed("invalid_argument", "payload_json is over 16 KiB");
    const { payload_json } = await adapter.act({ payload_json: args.payload_json });
    if (typeof payload_json !== "string") return failed("internal", "the adapter gave no payload_json");
    if (bytes(payload_json).length > MOST_PAYLOAD) return failed("resource_exhausted", "the answer is over 16 KiB");
    return { status: "succeeded", result: { payload_json: payload_json.toWellFormed() } };
  } catch (error) {
    return failed("internal", String(error).slice(0, 500) || "the adapter failed");
  }
}

function tellVisibility() {
  const ua = globalThis.navigator?.userAgent ?? "";
  const browser = /Edg\//.test(ua) ? "edge" : /Firefox\//.test(ua) ? "firefox" :
    /Chrome\//.test(ua) ? "chrome" : /Safari\//.test(ua) ? "safari" : undefined;
  worker.postMessage({ type: "page-visibility", visible: !document.hidden,
    focused: document.hasFocus?.() === true, ...(browser ? { browser } : {}) });
}

/** Lets coglets read and drive this page: `describe()` gives `{text}`, and
 *  `act({payload_json})` gives `{payload_json}`. Both may be async. Only a top-level page of
 *  Cogora's own origin may, never a frame or a copy elsewhere. Returns whether it may. */
export function registerPageAdapter({ describe, act }) {
  if (parent !== globalThis || !/^https?:$/.test(location.protocol) || location.origin !== cogora.origin) return false;
  adapter = { describe, act };
  tellVisibility();
  if (connected?.features?.includes("page-focus-v1")) {
    clearInterval(focusTimer);
    focusTimer = setInterval(() => { if (!document.hidden) tellVisibility(); }, 1000);
    focusTimer.unref?.();
  }
  return true;
}

// Private intervals never cross the parent boundary.
function pageReporting(session) { presence?.interval(session); }
function tellFace(state) {
  clearTimeout(facePatience);
  face = state;
  for (const listener of [...faces]) listener(state);
}
const handlers = {
  "page-reporting": ({ session }) => pageReporting(session),
  action({ action }) {
    const mine = worker;
    // An answer that comes after a restart is for a Worker that is gone.
    const answer = (done) => {
      if (mine !== worker) return;
      mine.postMessage({
        type: "outcome",
        outcome: { id: action.id, correlation_id: action.correlation_id, ...done },
      });
    };
    if (action.capability === "page.describe" || action.capability === "page.act") {
      return void adapt(action).then(answer);
    }
    answer(action.capability === "page.render" ? render(action.args) : failed("permission_denied", "not offered"));
  },
  "step-begin"({ coglet, wall }) {
    clearTimeout(overrun);
    const end = () => restart({ coglet, error: "a step overran its wall time" });
    // If this page was busy, the end of the step may be waiting to be read.
    overrun = setTimeout(() => { overrun = setTimeout(end, 250); }, wall / 1000 + 1000);
  },
  "step-end"() { clearTimeout(overrun); },
  broken: ({ error }) => restart({ error }),
  reply({ reply, ok, error }) {
    const { resolve, reject } = replies.get(reply);
    replies.delete(reply);
    if (error) reject(new Error(error)); else resolve(ok);
  },
  face: ({ state }) => tellFace(state),
  appearance({ appearance }) { for (const listener of [...appearances]) listener(appearance); },
  connect_changed({ kind, revision }) { for (const listener of [...changes]) listener({ kind, revision }); },
  status(data) {
    if (["connected", "disconnected", "signed-out", "terminated", "failed"].includes(data.event)) {
      clearInterval(focusTimer);
      if (data.event === "connected" && adapter &&
          data.features?.some(feature => ["page-adapter-v1", "page-focus-v1"].includes(feature))) {
        tellVisibility(); // Sample again; the Worker drops stale facts on disconnect.
        if (data.features.includes("page-focus-v1")) {
          focusTimer = setInterval(() => { if (!document.hidden) tellVisibility(); }, 1000);
          focusTimer.unref?.();
        }
      }
    }
    if (faceKind && ["disconnected", "signed-out", "failed"].includes(data.event)) tellFace(NO_FACE);
    if (["disconnected", "signed-out", "terminated"].includes(data.event)) presence?.reset();
    if (data.event === "connected") presence?.ready();
    notify(data);
  },
};
run();
// Own top-level web pages use the very same collector and Worker fences as
// Connect. Framed runtimes still wait for Connect's account-owned enable.
if (parent === globalThis && /^https?:$/.test(location.protocol) &&
    location.origin === new URL(import.meta.url).origin) reportPage();

document.addEventListener("click", (event) => {
  const source = event.target.closest?.("[data-coglet-click]");
  if (source) emit("page.click", { target: source.dataset.cogletClick });
});
document.addEventListener("submit", (event) => {
  const form = event.target.closest?.("[data-coglet-submit]");
  if (!form) return;
  event.preventDefault();
  emit("page.submit", { target: form.dataset.cogletSubmit, text: form.elements[0].value });
});

/** Look whether Cogora still knows this runtime, and connect again if not. */
export function check() { worker.postMessage({ type: "check" }); }
for (const event of ["focus", "blur"]) addEventListener(event, () => { if (adapter) tellVisibility(); });
document.addEventListener("visibilitychange", () => {
  if (adapter) tellVisibility();
  if (!document.hidden) check();
});
// The connection of the last network is dead, but nobody says so.
addEventListener("online", () => worker.postMessage({ type: "renew" }));

/** Register again, with the session that the browser has now. */
export function reconnect() { restart({}); }

/** A presence-only frame leaving the page must not retain a live runtime in bfcache. */
export function close() {
  clearInterval(focusTimer);
  clearTimeout(overrun);
  clearTimeout(retry);
  presence?.reset();
  leaveFace();
  worker.terminate();
  forget("the runtime closed");
}

/** Connect enables after account ownership is known; the server fences disclosure.
 *  Only a web page reports, so a copy of these files elsewhere needs no collector. */
export function reportPage() {
  if (!/^https?:$/.test(location.protocol)) return;
  loading ??= import("./page-presence.js").then((module) => {
    module.pageSink((message) => worker.postMessage(message));
    presence = module.presence;
    presence.enable();
  }).catch((error) => {
    loading = undefined;
    console.warn(`This page cannot report: ${error}`);
  });
}

/** Take part in Cogora's choice of the one face that shows, as "web" or "extension".
 *  Only a page that draws a face may ask. */
export function joinFace(kind) {
  if (kind !== "web" && kind !== "extension") throw new Error(`unknown face kind ${kind}`);
  if (faceKind) return; // A page has one face.
  faceKind = kind;
  tellFace(UNKNOWN_FACE);
  facePatience = setTimeout(() => tellFace(NO_FACE), FACE_PATIENCE);
  worker.postMessage({ type: "face-join", kind });
}
export function leaveFace() {
  if (!faceKind) return;
  faceKind = undefined;
  worker.postMessage({ type: "face-leave" });
  tellFace(NO_FACE);
}
/** Watch `{active, theirs, winner_kind}`: whether this page holds the lease, whether another
 *  face does (undefined while that is not known, so nothing should be drawn), and of which
 *  kind the winner is. Without arbitration both are false, and the page goes by what it
 *  knows itself. Returns a function that stops watching. */
export function watchFace(listener) {
  faces.add(listener);
  queueMicrotask(() => faces.has(listener) && listener(face));
  return () => faces.delete(listener);
}
// A page that is kept to be shown again stays: its lease runs out by itself.
addEventListener("pagehide", ({ persisted }) => { if (!persisted) leaveFace(); });

/** Watch the looks of the account's Cogent, as Cogora pushes their changes. Returns a
 *  function that stops watching. */
export function watchAppearance(listener) {
  appearances.add(listener);
  return () => appearances.delete(listener);
}

/** Watch `{kind, revision}`: Cogora says that the account's "settings" or "diary" changed.
 *  Returns a function that stops watching. */
export function watchConnect(listener) {
  changes.add(listener);
  return () => changes.delete(listener);
}

/** Send one page event to every coglet subscribed to it. */
export function emit(kind, payload) {
  if (kind === "page.submit" && payload?.target === "babybear-audit") throw new Error("reserved control");
  worker.postMessage({ type: "event", kind, payload });
}
/** Watch runtime status, from "connected" if it is. Returns a function that stops watching. */
export function watch(listener) {
  listeners.add(listener);
  const already = connected;
  if (already) queueMicrotask(() => listeners.has(listener) && listener(already));
  return () => listeners.delete(listener);
}
/** Drive or inspect a hosted coglet without Cogora. For development. */
export function inspect(op, coglet, extra = {}) {
  return new Promise((resolve, reject) => {
    const reply = nextReply++;
    replies.set(reply, { resolve, reject });
    worker.postMessage({ type: "command", reply, request: { ...extra, op, coglet } });
  });
}

/** Closed audit control for trusted first-party account code only. Not a page action,
 * postMessage handler or model tool. Resolves to local admission, NOT delivery. */
export async function submitAuditReport(report) {
  if (parent !== globalThis || !/^https?:$/.test(location.protocol) || location.origin !== cogora.origin ||
      location.origin !== new URL(import.meta.url).origin || !connected) throw new Error("first-party account face required");
  const text = JSON.stringify({ audit_report: report });
  if (new TextEncoder().encode(text).length > 4096) throw new Error("report too large");
  const value = JSON.parse(text).audit_report;
  const counts = { measured_turns: 4294967295, covered_sources: 65535, patches_verified: 65535, patches_unverified: 65535, scheduled_receipts: 65535 };
  const metrics = ['turn_age', 'prompt_bytes', 'model_rounds', 'reply_class', 'heard_shape', 'cogent_sync'];
  if (!value || Array.isArray(value) || Object.keys(value).length !== 6 ||
      Object.entries(counts).some(([key, max]) => !Number.isSafeInteger(value[key]) || value[key] < 0 || value[key] > max) ||
      !Array.isArray(value.unavailable_metrics) || value.unavailable_metrics.length > 6 ||
      value.unavailable_metrics.some((key, i, all) => !metrics.includes(key) || all.indexOf(key) !== i)) throw new Error("all measured counts and closed metrics required");
  return new Promise((resolve, reject) => {
    const reply = nextReply++;
    replies.set(reply, { resolve, reject });
    worker.postMessage({ type: "audit-report", text, reply });
  });
}

// Stores a coglet from ./guests in Cogora, or gives a stored one the code built
// last. Run build.sh first.
//
//   COGORA_URL=... COGORA_TOKEN=... node dev/store.mjs babybear /user/ME/demo/babybear
//   COGORA_URL=... COGORA_TOKEN=... node dev/store.mjs cogent /user/ME/cogent
//
// The cogent may also be at /user/ME/cogent/babybear.
//
//   COGORA_URL=... COGORA_TOKEN=... node dev/store.mjs connect /user/ME/connect
//   COGORA_URL=... COGORA_TOKEN=... node dev/store.mjs connect /user/ME/connect --only adopted
//
// The second one also starts: Cogora runs it, and it may send to ME's tabs. The third
// one stores what Softmax Connect makes Cogents from, bound to the adapter in
// CHAT_ADAPTER, or else to `connect-chat`. For a Primer an adopted Cogent uses the one in
// STEP_ADAPTER, or else `chat-model`, which has to offer `chat.step`. The limits in it hold when they are stored
// for the first time. After that, change them in Cogora. It writes nothing if one that is
// there would use an adapter without a limit, or one that is not registered, and first prints
// what it makes new and how to put back what it replaces. Keep that.
// `--only` stores one of the three: visitor, adopted or face.
//
// COGORA_TOKEN needs the scope `manage`. CF_ACCESS_CLIENT_ID and
// CF_ACCESS_CLIENT_SECRET are sent too if they are set.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const root = new URL("../", import.meta.url);
const BUDGETS = {
  compute: 50_000_000, compute_mode: "wamr-2.4.3-fast-cumulative-v1", memory_pages: 256,
  wall_time_us: 1_000_000, max_events: 64, host_bytes: 1_048_576,
};
/** Cogora checks code against the catalogs it brings, and does not know what a page
 *  offers. The tab does not use this one but core/src/page.catalog.json. */
const PAGE = {
  namespace: "page",
  events: { "page.click": { target: "tstr" }, "page.submit": { target: "tstr", text: "tstr" } },
  actions: {
    "page.render": { target: "tstr", text: "tstr" },
    // Cogora takes no operation without a field. The guest sends none, and the tab does not look here.
    "page.describe": { unused: "tstr" }, "page.act": { payload_json: "tstr" },
  },
};
export const demos = JSON.parse(readFileSync(new URL("guests/manifests.json", root)));
const base64 = (file) => readFileSync(new URL(file, root)).toString("base64");

/** Calls Cogora at `url` and returns the status and the body. */
export const caller = (url, headers = {}) => async (method, path, body) => {
  const json = body && { "content-type": "application/json" };
  const response = await fetch(url + path, { method, headers: { ...headers, ...json }, body: body && JSON.stringify(body) });
  const text = await response.text();
  let parsed = text;
  try { parsed = text && JSON.parse(text); } catch { /* not from Cogora */ }
  return { status: response.status, body: parsed };
};

/** Calls Cogora for what is at `path`. It throws at any answer but success and `also`. */
const caring = (call, path) => async (method, route, body, also) => {
  const answer = await call(method, route, body);
  if (answer.status >= 300 && answer.status !== also) {
    throw new Error(`storing ${path}: ${answer.status} ${JSON.stringify(answer.body)}`);
  }
  return answer;
};
/** The ids of the adapters that the user has registered. */
const registered = async (done) => new Set((await done("GET", "/v1/adapters")).body.adapters.map((a) => a.adapter_id));

/** Store `coglet`, an entry of manifests.json, at `path`. Returns the adapters
 *  that it asks for and the user has not registered. It is stored without those.
 *  If one is there already, it only gets the code and the adapters, and only if its
 *  revision is `expected`, where that is given. */
export async function store(call, path, { wasm, files = {}, adapter_bindings = {}, budgets: needs, ...manifest }, { budgets, ...meta } = {}, expected) {
  const done = caring(call, path);
  const { body: { revision } } = await done("POST", "/v1/revisions", {
    wasm_b64: base64(`build/${wasm}`),
    manifest: { version: "1.0", exclusive_outputs: [], ...manifest, budgets: { ...BUDGETS, ...needs, ...budgets } },
    files: {
      "catalogs/page.json": btoa(JSON.stringify(PAGE)),
      ...Object.fromEntries(Object.entries(files).map(([name, file]) => [name, base64(file)])),
    },
  });
  const known = await registered(done);
  const wanted = Object.entries(adapter_bindings);
  const code = { revision, adapter_bindings: Object.fromEntries(wanted.filter(([, id]) => known.has(id))) };
  const { status } = await done("POST", "/v1/coglets", { path, ...code, ...meta }, 409);
  if (status === 409) await done("PATCH", `/v1/coglets${path}`, { ...code, expected });
  return wanted.map(([, id]) => id).filter((id) => !known.has(id));
}

const DAY = 86_400;
/** What strangers may use in a day: `all` of them together, and `each`. */
const share = (cogents, all, each) => {
  const daily = (most) => Object.fromEntries(Object.entries(most).map(([what, max]) => [what, { max, per_s: DAY }]));
  return {
    limits: daily(all),
    // `read` is only there because one has to be.
    management: { actions: ["coglet.read"], max_coglets: cogents, limits: daily(each) },
  };
};
const TEMPLATES = ["visitor", "adopted", "face"];
/** Store the templates of Cogora's `--connect-templates PATH`, or `only` one of them. `steps`
 *  is an adapter with `chat.step`. */
export async function storeConnect(call, path, adapter, steps, only) {
  const bound = (name, also) => ({ ...demos[name], adapter_bindings: { "chat.complete": adapter, ...also } });
  const templates = {
    visitor: [bound("visitor"), share(500,
      { "chat.complete": 200 }, { "chat.complete": 40, "router.send": 400 })],
    // It uses `chat.step` only for its owner's Primer, and a `router.send` for each answer to that.
    adopted: [bound("cogent", { "chat.step": steps }), share(5000,
      { "chat.complete": 200, "chat.step": 600, "router.send": 3000 },
      { "chat.complete": 40, "chat.step": 200, "router.send": 400 })],
    face: [{ ...demos.babybear, adapter_bindings: {} }, {}],
  };
  const chosen = TEMPLATES.filter((name) => !only || name === only);
  if (!chosen.length) throw new Error(`there is no template '${only}'`);
  // What is there keeps its limits, and a missing one is no limit. An adapter that is not
  // registered would be taken from it, and from every Cogent that is opened until it is stored
  // right, for good: they follow a new revision, not new adapters. So look at all of them first.
  const there = {}, plan = [];
  for (const name of chosen) {
    const at = `${path}/${name}`, done = caring(call, at), known = await registered(done);
    const { status, body } = await done("GET", `/v1/coglets${at}`, undefined, 404);
    if (status === 404) {
      plan.push(`${at} is not there. It is made new.`);
      continue;
    }
    const refuse = (why) => { throw new Error(`${why}. Nothing was stored.`); };
    for (const [what, id] of Object.entries(templates[name][0].adapter_bindings)) {
      if (!known.has(id)) refuse(`there is no adapter '${id}', which ${at} needs for ${what}`);
      const open = Object.entries({ limits: body.limits, "management.limits": body.management?.limits })
        .filter(([, limits]) => !limits?.[what]).map(([where]) => where);
      if (open.length) refuse(`${at} has no limit on ${what} in ${open.join(" and ")}, set it in Cogora first`);
    }
    there[name] = body.revision;
    const { revision, adapter_bindings = {} } = body;
    plan.push(`${at} was at revision ${revision}. To put that back: PATCH /v1/coglets${at} ${JSON.stringify({ revision, adapter_bindings })}`);
  }
  for (const line of plan) console.log(line);
  const missing = new Set();
  // One that came in the meantime has no revision "", so it stays as it is.
  for (const name of chosen) {
    for (const id of await store(call, `${path}/${name}`, ...templates[name], there[name] ?? "")) missing.add(id);
  }
  return [...missing];
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values: { only }, positionals: [name, path, ...more] } = parseArgs({ allowPositionals: true, options: { only: { type: "string" } } });
  const { COGORA_URL, COGORA_TOKEN, CF_ACCESS_CLIENT_ID, CF_ACCESS_CLIENT_SECRET, CHAT_ADAPTER, STEP_ADAPTER } = process.env;
  const connect = name === "connect";
  if (!(connect || Object.hasOwn(demos, name ?? "")) || !path || more.length || !COGORA_URL || !COGORA_TOKEN
    || (only !== undefined && !(connect && TEMPLATES.includes(only)))) {
    console.error(`COGORA_URL=... COGORA_TOKEN=... node dev/store.mjs ${Object.keys(demos).join("|")}|connect PATH [--only ${TEMPLATES.join("|")}]`);
    process.exit(2);
  }
  const headers = { authorization: `Bearer ${COGORA_TOKEN}` };
  if (CF_ACCESS_CLIENT_ID) {
    headers["cf-access-client-id"] = CF_ACCESS_CLIENT_ID;
    headers["cf-access-client-secret"] = CF_ACCESS_CLIENT_SECRET;
  }
  const call = caller(COGORA_URL.replace(/\/$/, ""), headers), runs = name === "cogent";
  const tabs = `${path.split("/").slice(0, 3).join("/")}/runtimes`;
  const missing = connect ? await storeConnect(call, path, CHAT_ADAPTER ?? "connect-chat", STEP_ADAPTER ?? "chat-model", only)
    : await store(call, path, demos[name], runs ? { route_targets: [tabs] } : {});
  console.log(`Stored ${name} at ${path}${only ? `/${only}` : ""}.`);
  if (runs) {
    const { status, body } = await call("POST", `/v1/coglets${path}:start`);
    console.log(status < 300 ? "It runs." : `It does not run: ${status} ${JSON.stringify(body)}`);
    if (status >= 300) process.exitCode = 1;
  }
  for (const id of missing) console.log(`You have no adapter '${id}', so it is not bound to one. Register it and run this again.`);
}

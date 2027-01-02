// Owner settings stay in this page's memory, never in browser storage or page descriptions.
import { NAME } from "./playground/world.js";

export const TEXT_LIMITS = Object.freeze({ name: 24, about: 280, pronouns: 32, voice: 32, standing_instructions: 2000 });
const fields = [...Object.keys(TEXT_LIMITS), "memory_paused"];
const bytes = text => new TextEncoder().encode(text).length;
const headers = { Accept: "application/json" };
const blank = () => Object.fromEntries(fields.map(key => [key, key === "memory_paused" ? false : ""]));
function supported(value) {
  if (!value || Array.isArray(value) || typeof value !== "object" || !Number.isSafeInteger(value.revision) || value.revision < 0 || bytes(JSON.stringify(value)) > 8192)
    throw new Error("Invalid settings response.");
  const out = blank();
  for (const key of fields) if (Object.hasOwn(value, key)) {
    if (typeof value[key] !== typeof out[key] || (key in TEXT_LIMITS && [...value[key]].length > TEXT_LIMITS[key])) throw new Error("Invalid settings response.");
    out[key] = value[key];
  }
  return { ...value, ...out, revision: value.revision };
}
const errors = { 401: "Sign in again to edit settings.", 403: "These settings are not available to this account.",
  404: "Settings are not available here.", 422: "The server refused these settings. Check your changes.",
  503: "Settings are temporarily unavailable." };

export function settings({ navigate, renamed = () => {} }) {
  const $ = id => document.getElementById(id), panel = $("settings");
  const tab = Object.assign(document.createElement("button"), { id: "tab-settings", type: "button", textContent: "Settings", hidden: true, tabIndex: -1 });
  tab.setAttribute("role", "tab"); tab.setAttribute("aria-controls", "settings"); tab.setAttribute("aria-selected", "false");
  $("cogent-tabs").append(tab);
  const invalid = new Set();
  let owner, epoch = 0, loaded, draft = blank(), current, busy = false, uncertain = false;
  let mutation = 0; // Newer reads and writes make an older background read worthless.
  const available = () => !!owner && !panel.hidden && !document.hidden;
  const changed = () => loaded && fields.filter(key => draft[key] !== loaded[key]);
  const say = text => { $("settings-status").textContent = text; };
  function paint() {
    for (const key of fields) {
      const input = $(`setting-${key}`);
      if (!invalid.has(key)) input.removeAttribute("aria-invalid");
      if (invalid.has(key)) continue;
      // Writing an unchanged value could still disturb somebody who types.
      const property = key === "memory_paused" ? "checked" : "value";
      if (input[property] !== draft[key]) input[property] = draft[key];
      input.disabled = busy || !loaded || uncertain;
    }
    $("settings-save").disabled = busy || !loaded || !changed().length || !!current || uncertain || invalid.size > 0;
    $("settings-reconcile").hidden = !current || uncertain;
    $("settings-reconcile").disabled = busy;
    $("settings-refresh").disabled = busy;
  }
  function session(who) {
    const next = who?.state === "account" ? who.cogent : undefined;
    if (next === owner) return;
    owner = next; epoch++; mutation++; invalid.clear(); loaded = current = undefined; draft = blank(); busy = uncertain = false;
    tab.hidden = !owner;
    if (!owner && !panel.hidden) navigate("talk");
    say(""); paint();
  }
  // Cookie identity may change in another tab while a request is held. Check on both
  // sides of each operation as well as handling the runtime's sign-out notification.
  async function identity(run, background) {
    const response = await fetch("/v1/connect", { credentials: "same-origin", headers });
    if (run !== epoch) return false;
    // A passing failure of a read that nobody asked for must not drop what the person wrote.
    if (!response.ok) { if (!background || [401, 403].includes(response.status)) session(undefined); return false; }
    const who = await response.json();
    if (run !== epoch) return false;
    if (who.state !== "account" || who.cogent !== owner) { session(undefined); return false; }
    return true;
  }
  async function request(method, body) {
    const response = await fetch("/v1/connect/settings", { method, credentials: "same-origin",
      headers: method === "PUT" ? { ...headers, "Content-Type": "application/json" } : headers,
      ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
    if (response.status !== 200 && response.status !== 409) throw new Error(errors[response.status] ?? `Settings request failed (${response.status}).`);
    return { status: response.status, value: supported(await response.json()) };
  }
  /** In the background, after a change elsewhere, nothing is disabled and nothing of the
   *  person's is replaced. An uncertain save stays theirs to look into. */
  async function refresh({ background = false, revision } = {}) {
    if (!available() || busy) return false;
    if (background && (uncertain || (revision !== undefined && loaded?.revision >= revision))) return false;
    const run = epoch, mine = ++mutation;
    const stale = () => run !== epoch || (background && (mine !== mutation || busy || uncertain));
    if (!background) { busy = true; say("Loading settings…"); paint(); }
    try {
      if (!await identity(run, background) || stale()) return false;
      const { value } = await request("GET");
      if (stale() || !await identity(run, background) || stale()) return false;
      if (background && loaded && value.revision <= (current ?? loaded).revision) return false;
      if (loaded && changed().length) {
        current = value;
        say("Current settings fetched. Your draft is still here. Reconcile before saving.");
      } else {
        const news = !background || !loaded || !!current;
        loaded = value; draft = Object.fromEntries(fields.map(key => [key, value[key]])); current = undefined;
        renamed(value.name); if (news) say("Settings loaded.");
      }
      uncertain = false;
      if (background) paint();
      return true;
    } catch (error) { if (run === epoch && !background) say(error.message); return false; }
    finally { if (run === epoch && !background) { busy = false; paint(); } }
  }
  function edit(key, value) {
    if (!available() || busy || !loaded || uncertain || !fields.includes(key)) return false;
    if (key === "memory_paused") { if (typeof value !== "boolean") return false; }
    else if (typeof value !== "string" || [...value].length > TEXT_LIMITS[key] || (key === "name" && value !== "" && !NAME.test(value))) {
      invalid.add(key); $(`setting-${key}`).setAttribute("aria-invalid", "true");
      $("settings-save").disabled = true;
      say(`Check ${key.replaceAll("_", " ")}: maximum ${TEXT_LIMITS[key]} characters${key === "name" ? ", using letters, digits, spaces, hyphens and apostrophes" : ""}.`);
      return false;
    }
    invalid.delete(key); $(`setting-${key}`).removeAttribute("aria-invalid");
    draft[key] = value; say("Unsaved changes."); paint(); return true;
  }
  function reconcile() {
    if (!available() || busy || !current || uncertain) return false;
    // Keep only this draft's intentional changes; take unrelated changes from the server.
    const mine = Object.fromEntries(changed().map(key => [key, draft[key]]));
    loaded = current; current = undefined; draft = { ...Object.fromEntries(fields.map(key => [key, loaded[key]])), ...mine };
    say("Draft reconciled with current settings. Review it, then Save to retry."); paint(); return true;
  }
  async function save() {
    if (!available() || busy || !loaded || current || uncertain || !changed().length || invalid.size) return false;
    const patch = Object.fromEntries(changed().map(key => [key, draft[key]]));
    const body = { ...patch, if_revision: loaded.revision };
    if (bytes(JSON.stringify({ ...loaded, ...patch })) > 8192 || bytes(JSON.stringify(body)) > 16384) {
      say("Settings are too large to save."); return false;
    }
    const run = epoch; mutation++; busy = true; say("Saving…"); paint();
    let sent = false;
    try {
      if (!await identity(run)) return false;
      sent = true;
      const { status, value } = await request("PUT", body);
      if (run !== epoch || !await identity(run)) return false;
      if (status === 409) {
        current = value; say("Settings changed elsewhere. Your draft is still here. Reconcile and review before retrying."); return false;
      }
      loaded = value; draft = Object.fromEntries(fields.map(key => [key, value[key]]));
      renamed(value.name); say("Settings saved."); return true;
    } catch (error) {
      if (run === epoch) {
        uncertain = sent;
        say(`${error.message} ${sent ? "The canonical save may have committed. Fetch current settings before retrying." : "Not saved."}`);
      }
      return false;
    } finally { if (run === epoch) { busy = false; paint(); } }
  }
  for (const key of fields) $(`setting-${key}`).addEventListener("input", event => {
    edit(key, key === "memory_paused" ? event.target.checked : event.target.value);
  });
  $("settings-save").addEventListener("click", save);
  $("settings-refresh").addEventListener("click", refresh);
  $("settings-reconcile").addEventListener("click", reconcile);
  tab.hidden = true; paint();
  return { session, refresh, edit, save, reconcile,
    describe() {
      if (!owner) return "";
      return `Owner navigation: navigate talk | customize | settings.${available() ?
        ` Settings contain private text, not included here. ${busy ? "A request is pending." : !loaded ? "Use settings-refresh to load." : uncertain ? "Save outcome uncertain; use settings-refresh." : current ? "Conflict: settings-reconcile keeps your edits against the current revision; review then settings-save." :
          "Actions: setting name|about|pronouns|voice|instructions TEXT (empty clears); setting memory-paused true|false; settings-save (explicit save); settings-refresh."}` : ""}`;
    },
    async act(line) {
      if (!owner || document.hidden) return false;
      if (/^navigate (talk|customize|settings)$/.test(line)) return !!owner && navigate(line.split(" ")[1]);
      if (!available()) return false;
      if (line === "settings-save") return save();
      if (line === "settings-refresh") return refresh();
      if (line === "settings-reconcile") return reconcile();
      const match = /^setting (name|about|pronouns|voice|instructions|memory-paused)(?: (.*))?$/.exec(line);
      if (!match) return false;
      const key = { instructions: "standing_instructions", "memory-paused": "memory_paused" }[match[1]] ?? match[1];
      const value = match[2] ?? "";
      return edit(key, key === "memory_paused" ? value === "true" ? true : value === "false" ? false : undefined : value);
    },
  };
}

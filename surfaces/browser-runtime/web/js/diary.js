// Private diary content stays in page memory; descriptions expose controls, not entries.
export const DIARY_LIMITS = Object.freeze({ title: 120, mood: 32, body: 6144, owner_note: 1024 });
const bytes = value => new TextEncoder().encode(value).length;
const blank = () => ({ title: "", mood: "", body: "", owner_note: "" });
const headers = { Accept: "application/json" };
function supported(value) {
  if (!value || !Array.isArray(value.entries) || value.entries.length > 90 || bytes(JSON.stringify(value)) > 131072)
    throw new Error("Invalid diary response.");
  const ids = new Set(); let last = -1;
  for (const entry of value.entries) {
    if (!entry || !/^[a-zA-Z0-9]{24}$/.test(entry.id) || ids.has(entry.id) || !Number.isSafeInteger(entry.ts_ms) || entry.ts_ms < last || typeof entry.pinned !== "boolean")
      throw new Error("Invalid diary entry.");
    ids.add(entry.id); last = entry.ts_ms;
    for (const [key, cap] of Object.entries(DIARY_LIMITS))
      if (typeof entry[key] !== "string" || bytes(entry[key]) > cap || (key === "body" && !entry[key])) throw new Error("Invalid diary text.");
  }
  return value; // Retain unknown fields, but never send stored entries back as a patch.
}
export function diary({ navigate }) {
  const $ = id => document.getElementById(id), panel = $("diary");
  const tab = Object.assign(document.createElement("button"), { id: "tab-diary", type: "button", textContent: "Diary", hidden: true, tabIndex: -1 });
  tab.setAttribute("role", "tab"); tab.setAttribute("aria-controls", "diary"); tab.setAttribute("aria-selected", "false");
  $("cogent-tabs").append(tab);
  let owner, epoch = 0, loaded, draft = blank(), notes = new Map(), busy = false, blocked = false, fetched = false;
  let mutation = 0; // Newer reads and writes make an older background read worthless.
  let unpainted = false, pressed = false;
  const available = () => !!owner && !panel.hidden && !document.hidden;
  const say = text => { $("diary-status").textContent = text; };
  const valid = () => Object.entries(DIARY_LIMITS).every(([key, cap]) => bytes(draft[key]) <= cap) && !!draft.body;
  // A new list would take the focus from a field being typed in, or a button about to be used.
  const held = () => {
    const on = document.activeElement;
    return panel.contains(on) && (on.matches("input, textarea") || $("diary-entries").contains(on));
  };
  // Not between press and release: the button under the pointer would be gone before the click.
  const catchUp = () => setTimeout(() => { if (unpainted && !pressed && !held()) paint(); });
  panel.addEventListener("focusout", catchUp);
  panel.addEventListener("pointerdown", () => { pressed = true; });
  for (const end of ["pointerup", "pointercancel"]) addEventListener(end, () => { pressed = false; catchUp(); });
  function paint() {
    unpainted = false;
    for (const key of Object.keys(DIARY_LIMITS)) {
      const input = $(`diary-${key}`); input.value = draft[key]; input.disabled = busy || !loaded;
      input.setAttribute("aria-invalid", String(bytes(draft[key]) > DIARY_LIMITS[key]));
    }
    $("diary-create").disabled = busy || !loaded || blocked || !valid();
    $("diary-refresh").disabled = busy;
    $("diary-reconcile").hidden = !blocked || !fetched; $("diary-reconcile").disabled = busy;
    const ids = new Set((loaded?.entries ?? []).map(entry => entry.id));
    for (const id of notes.keys()) if (!ids.has(id)) notes.delete(id);
    const list = $("diary-entries"); list.replaceChildren();
    for (const entry of loaded?.entries ?? []) {
      const item = document.createElement("li"); item.dataset.id = entry.id;
      const heading = document.createElement("h2"); heading.textContent = entry.title || "Diary entry";
      const time = document.createElement("time"); time.textContent = new Date(entry.ts_ms).toLocaleString();
      const mood = document.createElement("p"); mood.textContent = entry.mood;
      const body = document.createElement("p"); body.className = "diary-body"; body.textContent = entry.body;
      const pin = Object.assign(document.createElement("button"), { type: "button", textContent: entry.pinned ? "Unpin" : "Pin", disabled: busy || blocked });
      pin.setAttribute("aria-pressed", String(entry.pinned)); pin.addEventListener("click", () => patch(entry.id, { pinned: !entry.pinned }));
      const label = document.createElement("label"); label.textContent = "Owner note (up to 1,024 UTF-8 bytes)";
      const note = document.createElement("textarea"); note.value = notes.get(entry.id) ?? entry.owner_note; note.disabled = busy;
      note.addEventListener("input", () => { notes.set(entry.id, note.value); note.setAttribute("aria-invalid", String(bytes(note.value) > 1024)); });
      label.append(note);
      const save = Object.assign(document.createElement("button"), { type: "button", textContent: "Save note", disabled: busy || blocked });
      save.addEventListener("click", () => patch(entry.id, { owner_note: notes.get(entry.id) ?? loaded.entries.find(each => each.id === entry.id)?.owner_note ?? entry.owner_note }));
      item.append(heading, time, mood, body, pin, label, save); list.append(item);
    }
  }
  function session(who) {
    const next = who?.state === "account" ? who.cogent : undefined;
    if (next === owner) return;
    owner = next; epoch++; mutation++; loaded = undefined; draft = blank(); notes.clear(); busy = blocked = fetched = false;
    tab.hidden = !owner;
    if (!owner && !panel.hidden) navigate("talk");
    say(""); paint();
  }
  // Match Settings: check cookie identity before and after every operation, and fence
  // held responses with the session epoch. Never paint another account's response.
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
  async function request(method, path = "", body) {
    const response = await fetch(`/v1/connect/diary${path}`, { method, credentials: "same-origin", headers: body === undefined ? headers : { ...headers, "Content-Type": "application/json" },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
    if (response.status !== 200) {
      const error = new Error(({ 401: "Sign in again.", 403: "Diary access denied.", 404: "Diary or entry unavailable.", 409: "Diary conflict or capacity unavailable.",
        413: "Diary request too large.", 422: "Invalid diary changes." })[response.status] ?? `Diary request failed (${response.status}).`);
      error.status = response.status; throw error;
    }
    return supported(await response.json());
  }
  /** In the background, after a change elsewhere, nothing is disabled and drafts stay. A
   *  save that may have committed stays the person's to look into. */
  async function refresh({ background = false } = {}) {
    if (!available() || busy || (background && blocked)) return false;
    const run = epoch, mine = ++mutation;
    const stale = () => run !== epoch || (background && (mine !== mutation || busy || blocked));
    if (!background) { busy = true; say("Loading diary…"); paint(); }
    try {
      if (!await identity(run, background) || stale()) return false;
      const value = await request("GET");
      if (stale() || !await identity(run, background) || stale()) return false;
      if (background) {
        if (loaded && JSON.stringify(value.entries) === JSON.stringify(loaded.entries)) return true;
        if (!loaded) say("Diary loaded.");
        loaded = value;
        if (pressed || held()) unpainted = true; else paint();
        return true;
      }
      loaded = value; fetched = true;
      say(blocked ? "Current diary fetched. Review entries and drafts, then reconcile explicitly before any retry." : "Diary loaded."); return true;
    } catch (error) { if (run === epoch && !background) say(error.message); return false; }
    finally { if (run === epoch && !background) { busy = false; paint(); } }
  }
  function edit(key, value) {
    if (!available() || busy || !loaded || !Object.hasOwn(DIARY_LIMITS, key) || typeof value !== "string") return false;
    draft[key] = value; say(bytes(value) > DIARY_LIMITS[key] ? `Too many UTF-8 bytes in ${key}.` : "Unsaved diary draft."); paint();
    return bytes(value) <= DIARY_LIMITS[key];
  }
  function reconcile() {
    if (!available() || busy || !blocked || !fetched) return false;
    blocked = false; say("Drafts retained. Review before explicitly creating or saving again; a previous create may already be listed."); paint(); return true;
  }
  async function write(method, path, body) {
    if (!available() || busy || !loaded || blocked || bytes(JSON.stringify(body)) > 16384) return false;
    const run = epoch; mutation++; busy = true; fetched = false; say("Saving diary…"); paint(); let sent = false, conflict = false;
    try {
      if (!await identity(run)) return false;
      sent = true;
      const value = await request(method, path, body);
      if (run !== epoch || !await identity(run)) return false;
      loaded = value;
      if (method === "POST") draft = blank();
      else if (Object.hasOwn(body, "owner_note")) notes.delete(path.slice(1));
      say("Diary saved."); return true;
    } catch (error) {
      if (run === epoch) {
        // Even a malformed/lost acknowledgement can follow a committed POST. No replay.
        blocked = sent; conflict = error.status === 409;
        say(`${error.message} ${sent ? "The save may have committed. Fetch current diary and reconcile before retrying. Drafts retained." : "Not saved."}`);
      }
      return false;
    } finally {
      if (run === epoch) {
        busy = false; paint();
        if (conflict) await refresh(); // GET only; never automatically repeat a write.
      }
    }
  }
  const create = () => valid() ? write("POST", "", { ...draft }) : false;
  function patch(id, changes) {
    if (!loaded?.entries.some(entry => entry.id === id)) return false;
    if (Object.hasOwn(changes, "owner_note") && (typeof changes.owner_note !== "string" || bytes(changes.owner_note) > 1024)) { say("Owner note exceeds 1,024 UTF-8 bytes."); return false; }
    return write("PATCH", `/${id}`, changes);
  }
  for (const key of Object.keys(DIARY_LIMITS)) $(`diary-${key}`).addEventListener("input", event => edit(key, event.target.value));
  $("diary-create").addEventListener("click", create); $("diary-refresh").addEventListener("click", refresh); $("diary-reconcile").addEventListener("click", reconcile);
  paint();
  return { session, refresh,
    describe() {
      if (!owner) return "";
      return `Owner navigation: navigate diary.${available() ? ` Private diary text is omitted. ${busy ? "Request pending." : blocked ? "Fetch diary-refresh, review entries, then diary-reconcile before retrying; create may already have committed." :
        "Actions: diary-refresh; diary-draft title|mood|body|owner_note TEXT (empty clears); diary-create; diary-pin ID true|false; diary-note ID TEXT (empty clears)."} Entry IDs (oldest first): ${(loaded?.entries ?? []).map(entry => entry.id).join(" ")}` : ""}`;
    },
    async act(line) {
      if (!owner || document.hidden) return false;
      if (line === "navigate diary") return navigate("diary");
      if (!available()) return false;
      if (line === "diary-refresh") return refresh();
      if (line === "diary-reconcile") return reconcile();
      if (line === "diary-create") return create();
      let match = /^diary-draft (title|mood|body|owner_note)(?: (.*))?$/.exec(line);
      if (match) return edit(match[1], match[2] ?? "");
      match = /^diary-pin ([a-zA-Z0-9]{24}) (true|false)$/.exec(line);
      if (match) return patch(match[1], { pinned: match[2] === "true" });
      match = /^diary-note ([a-zA-Z0-9]{24})(?: (.*))?$/.exec(line);
      if (match && loaded?.entries.some(entry => entry.id === match[1])) {
        const value = match[2] ?? "";
        if (bytes(value) <= 1024) notes.set(match[1], value);
        return patch(match[1], { owner_note: value });
      }
      return false;
    },
  };
}

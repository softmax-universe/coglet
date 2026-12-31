// Read-only bounded snapshots. Private entries and filters never leave page memory.
const headers = { Accept: "application/json" };
const bytes = value => new TextEncoder().encode(value).length;
export function logLimit(text = "100") {
  // Match the unsigned query contract, without accepting signs, decimals or exponents.
  if (!/^\d+$/.test(text) || BigInt(text) > 18446744073709551615n) throw new Error("Invalid unsigned limit.");
  return Number(BigInt(text) < 1n ? 1n : BigInt(text) > 500n ? 500n : BigInt(text));
}
export function logSnapshot(value, limit) {
  if (!value || !Array.isArray(value.entries) || value.entries.length > limit || bytes(JSON.stringify(value)) > 2097152)
    throw new Error("Invalid activity response.");
  for (const entry of value.entries) {
    if (!entry || typeof entry.id !== "string" || typeof entry.kind !== "string") throw new Error("Invalid activity entry.");
  }
  // Keep unknown fields and optional metadata as supplied, never synthesize cursors.
  return value;
}
const text = value => typeof value === "string" ? value : undefined;
const stamp = entry => typeof entry.ts_ms === "number" && Number.isFinite(entry.ts_ms) ? entry.ts_ms : undefined;
export function logSummary(entry) {
  const fallback = [entry.title, entry.text, entry.content, entry.message, entry.body].map(text).find(value => value !== undefined);
  return text(entry.summary) ?? (fallback === undefined ? undefined : Array.from(fallback).slice(0, 280).join(""));
}
export function activityLog({ navigate }) {
  const $ = id => document.getElementById(id), panel = $("activity-log");
  const tab = Object.assign(document.createElement("button"), { id: "tab-log", type: "button", textContent: "Activity", hidden: true, tabIndex: -1 });
  tab.setAttribute("role", "tab"); tab.setAttribute("aria-controls", "activity-log"); tab.setAttribute("aria-selected", "false");
  $("cogent-tabs").append(tab);
  let owner, epoch = 0, loaded, busy = false, draft = { kind: "", q: "", limit: "100" };
  const available = () => !!owner && !panel.hidden && !document.hidden;
  const say = message => { $("log-status").textContent = message; };
  function paint() {
    for (const key of ["kind", "q", "limit"]) { $(`log-${key}`).value = draft[key]; $(`log-${key}`).disabled = busy; }
    $("log-refresh").disabled = busy;
    const list = $("log-entries"); list.replaceChildren();
    const entries = [...(loaded?.entries ?? [])].sort((a, b) => {
      const x = stamp(a), y = stamp(b);
      return x === undefined ? y === undefined ? 0 : 1 : y === undefined ? -1 : y - x;
    });
    for (const entry of entries) {
      const item = document.createElement("li");
      const summary = document.createElement("p"); summary.textContent = logSummary(entry) ?? "Summary unavailable";
      const meta = document.createElement("p"), date = stamp(entry) === undefined ? undefined : new Date(entry.ts_ms);
      const when = date && Number.isFinite(date.getTime()) ? date.toLocaleString() : "Time unavailable";
      meta.textContent = `${text(entry.kind) || "Kind unavailable"} · ${when} · ${text(entry.status) ?? "Status unavailable"}`;
      const detail = document.createElement("p"); detail.textContent = text(entry.detail) ?? "Detail unavailable";
      item.append(meta, summary, detail); list.append(item);
    }
  }
  function session(who) {
    const next = who?.state === "account" ? who.cogent : undefined;
    if (next === owner) return;
    owner = next; epoch++; loaded = undefined; busy = false; draft = { kind: "", q: "", limit: "100" };
    tab.hidden = !owner;
    if (!owner && !panel.hidden) navigate("talk");
    say(""); paint();
  }
  async function identity(run) {
    const response = await fetch("/v1/connect", { credentials: "same-origin", headers });
    if (run !== epoch) return false;
    if (!response.ok) { session(undefined); return false; }
    const who = await response.json();
    if (run !== epoch) return false;
    if (who.state !== "account" || who.cogent !== owner) { session(undefined); return false; }
    return true;
  }
  function edit(key, value) {
    if (!available() || busy || typeof value !== "string" || value.length > 4096) return false;
    draft[key] = value; say("Filters changed. Refresh to fetch a new snapshot."); paint(); return true;
  }
  async function refresh() {
    if (!available() || busy) return false;
    let limit;
    try { limit = logLimit(draft.limit); } catch (error) { say(error.message); return false; }
    const query = new URLSearchParams({ kind: draft.kind, q: draft.q, limit: String(limit) });
    const run = epoch; busy = true; loaded = undefined; say("Loading activity…"); paint();
    try {
      if (!await identity(run) || !available()) return false;
      const response = await fetch(`/v1/connect/log?${query}`, { method: "GET", credentials: "same-origin", headers });
      if (run !== epoch) return false;
      if (response.status !== 200) throw new Error(response.status === 403 ? "Activity unavailable. Private telemetry may not be available to this browser." : `Activity unavailable (${response.status}).`);
      const value = logSnapshot(await response.json(), limit);
      if (run !== epoch || !await identity(run) || !available()) return false;
      loaded = value;
      say(value.entries.length ? "Activity snapshot loaded." : "No matching rows in this bounded snapshot. This does not mean there was no past conversation.");
      return true;
    } catch (error) {
      // JSON/network errors can contain response fragments; never echo them into the page.
      if (run === epoch) say(error.message === "Invalid activity response." || error.message === "Invalid activity entry." ? "Invalid activity response." :
        "Activity unavailable. Private telemetry may not be available to this browser. Refresh to try again.");
      return false;
    }
    finally { if (run === epoch) { busy = false; paint(); } }
  }
  for (const key of ["kind", "q", "limit"]) $(`log-${key}`).addEventListener("input", event => edit(key, event.target.value));
  $("log-refresh").addEventListener("click", refresh);
  paint();
  return { session, refresh,
    describe() {
      if (!owner) return "";
      return `Owner navigation: navigate log.${available() ? ` Private activity text and filters are omitted. ${busy ? "Request pending." : "Actions: log-refresh; log-filter kind|q|limit TEXT (empty clears kind/q). Refresh replaces a bounded snapshot, not complete history. IDs are not stable cursors."}` : ""}`;
    },
    async act(line) {
      if (!owner || document.hidden) return false;
      if (line === "navigate log") return navigate("log");
      if (!available()) return false;
      if (line === "log-refresh") return refresh();
      const match = /^log-filter (kind|q|limit)(?: (.*))?$/.exec(line);
      return match ? edit(match[1], match[2] ?? "") : false;
    },
  };
}

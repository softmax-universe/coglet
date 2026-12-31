// Owner-only Growth & changes view of GET /v1/connect/growth. Read only, text only (no innerHTML),
// and the answer stays in page memory: descriptions expose controls, never events or notes.

const headers = { Accept: "application/json" };
const FALLBACK = new Map([["patch_applied", "applied"], ["patch_verified", "verified"],
  ["patch_rolled_back", "rolled_back"], ["forge_scheduled", "scheduled"]]);
const STATUSES = new Set([...FALLBACK.values(), "observed"]);
const METRICS = [["turns", "turns", ""], ["success_pct", "success", "%"], ["p50_ms", "p50", " ms"],
  ["p95_ms", "p95", " ms"], ["simplifications", "simplifications", ""]];
const COUNTS = [["talk_turns", "Talk turns"], ["diary_entries", "Diary entries"], ["journal_entries", "Journal entries"]];
const JOURNAL_SHOWN = 100;

const object = value => !!value && typeof value === "object" && !Array.isArray(value);
const text = value => typeof value === "string" && value.trim() ? value.trim() : undefined;
const number = value => typeof value === "number" && Number.isFinite(value) ? value : undefined;
const whole = value => Number.isSafeInteger(value) && value >= 0 ? value : undefined;
const time = value => number(value) > 0 && Number.isFinite(new Date(value).getTime()) ? value : undefined;
const cut = (value, most) => value.length > most ? `${value.slice(0, most).toWellFormed()}… (shortened)` : value;
const when = value => `${new Date(value).toISOString().slice(0, 16).replace("T", " ")} UTC`;

/** Timeline entries are required. Each other section is optional: one that is absent or has
 *  another shape is unavailable (undefined), never empty or zero. */
export function growthSnapshot(value) {
  const entries = Array.isArray(value) ? value : value?.entries;
  if (!Array.isArray(entries) || entries.length > 100 || !entries.every(object)
    || new TextEncoder().encode(JSON.stringify(value)).length > 2097152) throw new Error("Invalid growth response.");
  const { adoption, counts, memory, milestones } = value;
  const adopted = { created_at_ms: time(adoption?.created_at_ms), day_count: whole(adoption?.day_count) || undefined };
  return {
    entries,
    adoption: adopted.created_at_ms === undefined && adopted.day_count === undefined ? undefined : adopted,
    counts: object(counts) ? counts : undefined,
    memory: object(memory) ? memory : undefined,
    milestones: Array.isArray(milestones) ? milestones : undefined,
  };
}

/** What the producer reported, ready to show. Its own status wins over one told by its kind. */
export function growthEntry(item) {
  const kind = text(item.kind);
  return {
    kind,
    axis: item.axis === "success" ? "reliability" : text(item.axis),
    status: text(item.status) ?? FALLBACK.get(kind) ?? "observed",
    summary: text(item.summary),
    target: text(item.target),
    ts_ms: time(item.ts_ms),
    metrics: object(item.metrics) ? item.metrics : {},
  };
}

/** For display only: latest reported time first, records without one last. The source is
 *  oldest first, so ties and untimed records go in reverse of it. */
export function latestFirst(records, stamp) {
  return [...records].reverse().sort((a, b) => (time(stamp(b)) ?? 0) - (time(stamp(a)) ?? 0));
}

/** Headline values of entries that are latest first, from reported metrics only. */
export function summarizeGrowth(entries) {
  const count = status => entries.filter(entry => entry.status === status).length;
  const sample = key => {
    const all = entries.map(entry => number(entry.metrics[key])).filter(value => value !== undefined);
    return { latest: all[0], delta: all.length > 1 ? all[0] - all.at(-1) : undefined };
  };
  return {
    applied: count("applied"), verified: count("verified"), rolledBack: count("rolled_back"), scheduled: count("scheduled"),
    success: sample("success_pct"), p50: sample("p50_ms"),
  };
}

export function renderGrowth(container, snapshot, doc = globalThis.document) {
  const el = (tag, className, content, ...children) => {
    const node = doc.createElement(tag);
    if (className) node.className = className;
    if (content !== undefined) node.textContent = content;
    node.append(...children);
    return node;
  };
  const note = content => el("p", "growth-note", content);
  const card = (label, value, extra) => el("div", "growth-card", undefined,
    el("span", "growth-label", label), el("strong", "growth-value", value), ...(extra ? [el("span", "growth-note", extra)] : []));
  const parts = [];
  const part = (title, ...nodes) => parts.push(el("h3", "", title), ...nodes);

  const { adoption, counts, memory, milestones } = snapshot;
  part("Adoption", note([
    adoption?.day_count === undefined ? "Day count unavailable" : `Day ${adoption.day_count}`,
    adoption?.created_at_ms === undefined ? "adoption time unavailable" : `adopted ${when(adoption.created_at_ms)}`,
  ].join(" · ")));

  part("Stored now", note("What is kept at the moment, within its bounds. Not lifetime totals."),
    el("div", "growth-metrics", undefined, ...COUNTS.map(([key, label]) => card(label, String(whole(counts?.[key]) ?? "Unavailable")))));

  const milestone = item => el("li", "", [
    cut(text(item?.kind) ?? "Unrecognized milestone", 200),
    ...(whole(item?.count) === undefined ? [] : [`count ${item.count}`]),
    ...(time(item?.ts_ms) === undefined ? [] : [when(item.ts_ms)]),
  ].join(" · "));
  part("Milestones", !milestones ? note("Milestones unavailable.") : !milestones.length ? note("No milestones reported.")
    : el("ul", "growth-records", undefined, ...milestones.slice(0, 100).map(milestone)));

  const entries = latestFirst(snapshot.entries, item => item.ts_ms).map(growthEntry);
  if (!entries.length) part("Events", note("No events returned."));
  else {
    const summary = summarizeGrowth(entries);
    const delta = ({ delta = 0 }, unit) => Math.round(delta) ? `${delta > 0 ? "+" : ""}${Math.round(delta)}${unit} since the earliest reported` : "";
    const value = ({ latest }, unit) => latest === undefined ? "Unavailable" : `${Math.round(latest)}${unit}`;
    const list = el("ol", "growth-timeline", undefined, ...entries.map(entry => {
      const meta = el("div", "growth-meta");
      if (entry.axis) meta.append(el("span", "growth-badge", cut(entry.axis, 200)));
      meta.append(el("span", `growth-badge${STATUSES.has(entry.status) ? ` status-${entry.status}` : ""}`,
        entry.status === "rolled_back" ? "rolled back" : cut(entry.status, 200)));
      for (const extra of [entry.kind, entry.target]) if (extra) meta.append(el("span", "growth-target", cut(extra, 200)));
      meta.append(el("time", "growth-time", entry.ts_ms === undefined ? "Time unavailable" : when(entry.ts_ms)));
      const metrics = METRICS.flatMap(([key, label, unit]) => number(entry.metrics[key]) === undefined ? [] : [`${label} ${entry.metrics[key]}${unit}`]);
      return el("li", "growth-item", undefined, meta, el("p", "growth-summary", cut(entry.summary ?? "Summary unavailable", 2000)),
        ...(metrics.length ? [note(metrics.join(" · "))] : []));
    }));
    part("Events", note("By reported time, latest first. These are the events returned, not a complete history."),
      el("div", "growth-metrics", undefined,
        card("Success", value(summary.success, "%"), delta(summary.success, "%")),
        card("Median latency", value(summary.p50, " ms"), delta(summary.p50, " ms")),
        card("Applied or verified events", String(summary.applied + summary.verified), [
          summary.scheduled ? `${summary.scheduled} scheduled` : "",
          summary.rolledBack ? `${summary.rolledBack} rolled back` : "",
        ].filter(Boolean).join(" · "))),
      list);
  }

  if (!memory) part("Memory", note("Memory unavailable."));
  else {
    const { notes, journal } = memory;
    part("Memory", typeof notes !== "string" ? note("Notes unavailable.") : !notes ? note("No notes stored.")
      : el("p", "growth-memory", cut(notes, 16384)));
    if (!Array.isArray(journal)) parts.push(note("Journal unavailable."));
    else if (!journal.length) parts.push(note("No journal records stored."));
    else {
      const records = latestFirst(journal, item => item?.t);
      parts.push(el("ul", "growth-records", undefined, ...records.slice(0, JOURNAL_SHOWN).map(item => el("li", "",
        `${time(item?.t) === undefined ? "Time unavailable" : when(item.t)} · ${cut(text(item?.did) ?? "Details unavailable", 2000)}`))));
      if (records.length > JOURNAL_SHOWN) parts.push(note(`${records.length - JOURNAL_SHOWN} more journal records are not shown.`));
    }
  }
  container.replaceChildren(...parts);
}

/** The page's Growth section, which is part of Talk. */
export function growth({ navigate }) {
  const $ = id => document.getElementById(id), section = $("growth"), body = $("growth-body"), button = $("growth-refresh");
  let owner, epoch = 0, pending;
  const available = () => !!owner && !$("talk-content").hidden && !document.hidden;
  const say = message => { $("growth-status").textContent = message; };
  function session(who) {
    const next = who?.state === "account" ? who.cogent : undefined;
    if (next === owner) return;
    owner = next; epoch++; pending = undefined; body.replaceChildren();
    section.hidden = !owner; button.disabled = false;
    say(owner ? "Growth is not loaded. Refresh to fetch it." : "");
  }
  // The cookie may name another account by now: check before and after, and drop late answers.
  async function identity(run) {
    const response = await fetch("/v1/connect", { credentials: "same-origin", headers });
    if (run !== epoch) return false;
    if (!response.ok) { session(undefined); return false; }
    const who = await response.json();
    if (run !== epoch) return false;
    if (who.state !== "account" || who.cogent !== owner) { session(undefined); return false; }
    return true;
  }
  async function load(run) {
    button.disabled = true; body.replaceChildren(); say("Loading growth…");
    try {
      if (!await identity(run)) return false;
      const response = await fetch("/v1/connect/growth", { credentials: "same-origin", headers });
      if (run !== epoch) return false;
      if (response.status !== 200) { say(`Growth unavailable (${response.status}).`); return false; }
      const snapshot = growthSnapshot(await response.json());
      if (run !== epoch || !await identity(run)) return false;
      renderGrowth(body, snapshot); say("Growth snapshot loaded.");
      return true;
    } catch {
      // Errors can quote parts of an answer; never echo them into the page.
      if (run === epoch) say("Growth unavailable or invalid. Refresh to try again.");
      return false;
    } finally { if (run === epoch) button.disabled = false; }
  }
  /** Resolves to whether an answer is shown. A call during a request shares its answer. */
  function refresh() {
    if (!owner) return Promise.resolve(false);
    const run = epoch;
    return pending ??= load(run).finally(() => { if (run === epoch) pending = undefined; });
  }
  button.addEventListener("click", refresh);
  return { session, refresh,
    describe() {
      if (!owner) return "";
      return `Owner navigation: navigate growth.${available() ? ` Private growth events and memory are omitted. ${pending ? "Request pending." : "Action: growth-refresh."}` : ""}`;
    },
    async act(line) {
      if (!owner || document.hidden) return false;
      if (line === "navigate growth") {
        if (!await navigate("talk")) return false;
        section.scrollIntoView();
      } else if (line !== "growth-refresh" || !available()) return false;
      return await refresh() && available();
    },
  };
}

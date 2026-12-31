import assert from "node:assert/strict";
import { test } from "node:test";
import { growthEntry, growthSnapshot, latestFirst, renderGrowth, summarizeGrowth } from "../web/js/playground/growth.js";

function makeFakeDoc() {
  class FakeElement {
    constructor(tag) {
      this.tag = tag;
      this.className = "";
      this.textContent = "";
      this.children = [];
    }
    append(...nodes) {
      this.children.push(...nodes);
    }
    replaceChildren(...nodes) {
      this.children = [...nodes];
    }
  }
  return { createElement: (tag) => new FakeElement(tag) };
}
const all = (node) => [node, ...node.children.flatMap(all)];
const words = (node) => all(node).map((each) => each.textContent).filter(Boolean).join("\n");
const render = (value) => {
  const doc = makeFakeDoc(), container = doc.createElement("div");
  renderGrowth(container, growthSnapshot(value), doc);
  return { text: words(container), nodes: all(container) };
};

test("entries are required, and absent or misshapen enrichment is unavailable", () => {
  for (const bad of [null, {}, { entries: null }, { entries: [null] }, { entries: [[]] }, { entries: ["x"] },
    { entries: Array.from({ length: 101 }, () => ({})) }, { entries: [{ summary: "🐝".repeat(600000) }] }]) {
    assert.throws(() => growthSnapshot(bad), /Invalid growth response/);
  }
  const absent = { entries: [], adoption: undefined, counts: undefined, memory: undefined, milestones: undefined };
  assert.deepEqual(growthSnapshot({ entries: [] }), absent);
  assert.deepEqual(growthSnapshot([]), absent);
  assert.deepEqual(growthSnapshot({ entries: [], adoption: {}, counts: 3, memory: [], milestones: {} }), absent);
  assert.equal(growthSnapshot({ entries: Array.from({ length: 100 }, () => ({})) }).entries.length, 100);

  const missing = render({ entries: [{ summary: "Kept" }] });
  for (const each of ["Day count unavailable", "adoption time unavailable", "Milestones unavailable.", "Memory unavailable.", "Kept"]) {
    assert.ok(missing.text.includes(each), each);
  }
  assert.equal(missing.text.match(/^Unavailable$/gm).length, 5); // three counts and two metrics
  const empty = render({ entries: [], counts: { talk_turns: 0, diary_entries: 0, journal_entries: 0 },
    memory: { notes: "", journal: [] }, milestones: [] });
  for (const each of ["Not lifetime totals", "No milestones reported.", "No events returned.", "No notes stored.", "No journal records stored."]) {
    assert.ok(empty.text.includes(each), each);
  }
  assert.equal(empty.text.match(/^0$/gm).length, 3);
  assert.ok(!empty.text.includes("Unavailable"));
});

test("an empty timeline keeps adoption, counts, milestones and memory", () => {
  const { text } = render({
    entries: [], adoption: { created_at_ms: 86_400_000, day_count: 1, later: true }, counts: { talk_turns: 4 },
    memory: { notes: "Likes tea", journal: [{ t: 60_000, did: "first" }, { t: 120_000, did: "second" }, { ts_ms: 5, note: "other shape" }, null] },
    milestones: [{ kind: "created", ts_ms: 86_400_000 }, { kind: "talk_turns", count: 4 }, {}],
  });
  assert.match(text, /Day 1 · adopted 1970-01-02 00:00 UTC/);
  assert.match(text, /created · 1970-01-02 00:00 UTC\ntalk_turns · count 4\nUnrecognized milestone/);
  assert.match(text, /Likes tea/);
  assert.match(text, /00:02 UTC · second\n1970-01-01 00:01 UTC · first\nTime unavailable · Details unavailable\nTime unavailable · Details unavailable/);
  assert.ok(!text.includes("other shape"));
});

test("explicit status wins, kinds only fill a missing one, and nothing else implies success", () => {
  const status = (entry) => growthEntry(entry).status;
  assert.equal(status({ kind: "patch_applied" }), "applied");
  assert.equal(status({ kind: "patch_verified" }), "verified");
  assert.equal(status({ kind: "patch_rolled_back" }), "rolled_back");
  assert.equal(status({ kind: "forge_scheduled" }), "scheduled");
  for (const kind of ["patch_failed", "digest", "answer", "audit_denied", "constructor", undefined]) {
    assert.equal(status({ kind }), "observed", kind);
  }
  assert.equal(status({ kind: "patch_applied", status: "rolled_back" }), "rolled_back");
  assert.equal(status({ kind: "patch_verified", status: "failed" }), "failed");
  assert.equal(growthEntry({ axis: "success" }).axis, "reliability");
  assert.equal(growthEntry({ axis: "new-axis" }).axis, "new-axis");
  assert.equal(growthEntry({}).summary, undefined);
});

test("display is latest first from an oldest-first source and uses reported metrics only", () => {
  const source = [
    { summary: "untimed" },
    { ts_ms: 1000, status: "scheduled", summary: "baseline", metrics: { success_pct: 88, p50_ms: 1200, turns: 3 } },
    { ts_ms: 2000, status: "applied", summary: "tie older" },
    { ts_ms: 2000, status: "rolled_back", summary: "tie newer", metrics: { p50_ms: "5", idle_ms: 9 } },
    { ts_ms: 3000, kind: "patch_verified", summary: "faster", metrics: { success_pct: 96, p50_ms: 820 }, future: { x: 1 } },
  ];
  const ordered = latestFirst(source, (entry) => entry.ts_ms);
  assert.deepEqual(ordered.map((entry) => entry.summary), ["faster", "tie newer", "tie older", "baseline", "untimed"]);
  assert.equal(source[0].summary, "untimed"); // not sorted in place
  assert.deepEqual(summarizeGrowth(ordered.map(growthEntry)), {
    applied: 1, verified: 1, rolledBack: 1, scheduled: 1,
    success: { latest: 96, delta: 8 }, p50: { latest: 820, delta: -380 },
  });
  const { text } = render({ entries: source });
  assert.match(text, /success 88% · p50 1200 ms|turns 3 · success 88% · p50 1200 ms/);
  assert.ok(!text.includes("idle"));
});

test("all returned events are listed and producer text stays text, within bounds", () => {
  const payload = "<img src=x onerror=alert(1)>";
  const entries = Array.from({ length: 100 }, (_, i) => ({ ts_ms: 1_700_000_000_000 + i, summary: i === 99 ? payload : `Change #${i}` }));
  entries[0].summary = "🐝".repeat(3000);
  const { text, nodes } = render({ entries, memory: { notes: payload, journal: Array.from({ length: 130 }, (_, t) => ({ t: t + 1, did: "did" })) } });
  assert.equal(nodes.filter((node) => node.className === "growth-item").length, 100);
  assert.ok(text.includes(payload));
  assert.ok(!nodes.some((node) => node.tag === "img" || "innerHTML" in node));
  assert.match(text, /\(shortened\)/);
  assert.ok(text.isWellFormed());
  assert.match(text, /30 more journal records are not shown\./);
});

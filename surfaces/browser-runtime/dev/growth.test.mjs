import assert from "node:assert/strict";
import { test } from "node:test";
import { parseGrowthEntries, renderGrowth, summarizeGrowth } from "../web/js/playground/growth.js";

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

function collectText(node) {
  return [node.textContent, ...node.children.map(collectText)].filter(Boolean).join(" ");
}

test("parseGrowthEntries normalizes payloads and sorts newest-first", () => {
  const entries = parseGrowthEntries({
    entries: [
      null,
      { summary: "   " },
      { ts_ms: 1000, axis: "latency", status: "applied", summary: "Older patch" },
      { ts_ms: 3000, axis: "unknown", status: "unknown", summary: "Newest observation" },
      { ts_ms: 2500, axis: "success", status: "rolled_back", target: "browser", summary: "Legacy axis alias" },
      { ts_ms: 2000, axis: "reliability", status: "rolled_back", target: "browser", summary: "Rolled back patch" },
    ],
  });
  assert.equal(entries.length, 4);
  assert.equal(entries[0].summary, "Newest observation");
  assert.equal(entries[0].axis, "meta");
  assert.equal(entries[0].status, "observed");
  assert.equal(entries[1].summary, "Legacy axis alias");
  assert.equal(entries[1].axis, "reliability");
  assert.equal(entries[2].summary, "Rolled back patch");
  assert.equal(entries[3].summary, "Older patch");
  assert.deepEqual(parseGrowthEntries(null), []);
});

test("summarizeGrowth computes metrics, deltas, and status counts", () => {
  const entries = parseGrowthEntries([
    { ts_ms: 3000, axis: "latency", status: "verified", summary: "Faster", metrics: { success_pct: 96, p50_ms: 820 } },
    { ts_ms: 2000, axis: "simplification", status: "applied", summary: "Trimmed prompt" },
    { ts_ms: 1500, axis: "reliability", status: "rolled_back", summary: "Reverted" },
    { ts_ms: 1000, axis: "reliability", status: "scheduled", summary: "Baseline", metrics: { success_pct: 88, p50_ms: 1200 } },
  ]);
  const summary = summarizeGrowth(entries);
  assert.equal(summary.applied, 1);
  assert.equal(summary.verified, 1);
  assert.equal(summary.rolledBack, 1);
  assert.equal(summary.scheduled, 1);
  assert.equal(summary.latestSuccessPct, 96);
  assert.equal(summary.successDeltaPct, 8);
  assert.equal(summary.latestP50Ms, 820);
  assert.equal(summary.p50DeltaMs, -380);
});

test("renderGrowth caps at 20 items and keeps untrusted HTML as literal textContent", () => {
  const doc = makeFakeDoc();
  const container = doc.createElement("div");
  const payload = "<img src=x onerror=alert(1)>";
  const entries = Array.from({ length: 25 }, (_, i) => ({
    ts_ms: 1700000000000 + i * 60000,
    axis: "reliability",
    status: "applied",
    target: i === 24 ? payload : "helper",
    summary: i === 24 ? payload : `Change #${i}`,
    metrics: i === 24 ? { success_pct: 98, p50_ms: 900 } : undefined,
  }));

  const normalized = parseGrowthEntries(entries);
  renderGrowth(container, normalized, doc);

  assert.equal(container.children.length, 2);
  const [metrics, timeline] = container.children;
  assert.equal(metrics.children.length, 3);
  assert.equal(timeline.children.length, 20);
  assert.ok(collectText(timeline.children[0]).includes(payload));
  assert.equal("innerHTML" in container, false);
});

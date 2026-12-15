// Logarithmic temporal compression for JS/Node hosts. Mirrors `sdk/memory/src/{diary,sleep,
// context}.rs` (TemporalTimeline): an L0 verbatim hot window, L1 episode summaries, L2
// chapter digests (recursively folded), durable facts, a queryable raw archive, and an
// immutable-prefix renderer. Pure and domain-agnostic: no clock, network, RNG or imports.
// Snapshots (`toJSON`) are byte-compatible with the Rust `TemporalTimeline::to_json`.

export const DEFAULT_CONFIG = Object.freeze({
  hot_limit: 20,
  rollup_chunk: 10,
  l1_limit: 8,
  l2_fanin: 4,
  l2_limit: 8,
  max_facts: 64,
  max_summary_chars: 480,
});
export const MAX_EVENT_BYTES = 16 * 1024;
export const MAX_FACT_KEY_CHARS = 96;
export const MAX_FACT_VALUE_CHARS = 256;
export const L2_HEADER = '## Earlier chapters (oldest->newest)';
export const L1_HEADER = '## Recent episodes (oldest->newest)';
export const FACTS_HEADER = '## Durable facts';
export const L0_HEADER = '## Hot window (verbatim)';

export class TemporalError extends Error {
  constructor(code, detail = '') {
    super(detail ? `${code}: ${detail}` : code);
    this.name = 'TemporalError';
    this.code = code; // invalid | limit | clock_regressed | unknown_id | corrupt
    this.detail = detail;
  }
}

const utf8Len = (s) => new TextEncoder().encode(s).length;
const chars = (s) => Array.from(s);
const oneLine = (s) => s.split(/\s+/u).filter(Boolean).join(' ');
const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0); // UTF-16 order == byte order for our ASCII ids

function clip(text, max) {
  const cs = chars(text);
  if (cs.length <= max) return text;
  return cs.slice(0, Math.max(0, max - 1)).join('') + '…';
}

export function validateConfig(c) {
  const int = (v) => Number.isInteger(v);
  if (!int(c.hot_limit) || c.hot_limit < 1 || c.hot_limit > 4096) throw new TemporalError('invalid', 'hot_limit');
  if (!int(c.rollup_chunk) || c.rollup_chunk < 1 || c.rollup_chunk > c.hot_limit) throw new TemporalError('invalid', 'rollup_chunk');
  if (!int(c.l2_fanin) || c.l2_fanin < 2 || c.l2_fanin > 64) throw new TemporalError('invalid', 'l2_fanin');
  if (!int(c.l1_limit) || c.l1_limit < c.l2_fanin || c.l1_limit > 1024) throw new TemporalError('invalid', 'l1_limit');
  if (!int(c.l2_limit) || c.l2_limit < c.l2_fanin || c.l2_limit > 1024) throw new TemporalError('invalid', 'l2_limit');
  if (!int(c.max_facts) || c.max_facts < 1 || c.max_facts > 4096) throw new TemporalError('invalid', 'max_facts');
  if (!int(c.max_summary_chars) || c.max_summary_chars < 32 || c.max_summary_chars > 8192) throw new TemporalError('invalid', 'max_summary_chars');
  return c;
}

/** Deterministic extractive summary used when no summarizer is injected or it fails. */
export function fallbackSummary(req) {
  const n = req.items.length;
  if (n === 0) return '';
  const head = `${req.items[0][0]}-${req.items[n - 1][0]} (${n} ${req.level === 1 ? 'events' : 'summaries'}): `;
  let picks;
  if (n <= 4) picks = [...Array(n).keys()];
  else {
    picks = [0, 1, 2, 3].map((k) => Math.floor((k * (n - 1)) / 3));
    picks = picks.filter((v, i) => i === 0 || v !== picks[i - 1]);
  }
  const room = Math.max(0, req.max_chars - chars(head).length);
  const per = Math.max(Math.max(0, Math.floor(room / picks.length) - 3), 8);
  const body = picks.map((i) => clip(oneLine(req.items[i][1]), per)).join(' | ');
  return clip(head + body, req.max_chars);
}

const isThenable = (v) => v && typeof v.then === 'function';

export class TemporalTimeline {
  constructor(config = {}) {
    this.config = validateConfig({ ...DEFAULT_CONFIG, ...config });
    this.next_event = 1;
    this.next_l1 = 1;
    this.next_l2 = 1;
    this.last_ms = null;
    this.l0 = [];
    this.l1 = [];
    this.l2 = [];
    this.facts = [];
    this.archived_facts = [];
    this.event_archive = new Map();
    this.summary_archive = new Map();
    this._queue = Promise.resolve();
  }

  get totalEvents() { return this.next_event - 1; }
  get archivedEventCount() { return this.event_archive.size; }

  // ---- append -----------------------------------------------------------------------
  /**
   * Synchronous append. `hooks.summarizer(req) -> string` and `hooks.facts(events) ->
   * [{kind,key,value}]` are optional. A summarizer that throws, returns blank, or returns a
   * promise (use `appendAsync`) falls back to the deterministic summary.
   */
  append(atMs, text, { boundary = false, hooks = {} } = {}) {
    const { report, steps } = this._admit(atMs, text, boundary);
    let step = steps.next();
    while (!step.done) {
      const req = step.value;
      let reply = null;
      try {
        const out = hooks.summarizer ? hooks.summarizer(req) : null;
        reply = isThenable(out) ? (out.catch?.(() => {}), null) : out;
      } catch { reply = null; }
      step = steps.next(reply);
    }
    this._finishFacts(report, hooks);
    return report;
  }

  /**
   * Async append for LLM summarizers. Appends are serialized, each summarizer call is
   * bounded by `timeoutMs` (default 30s), and any rejection/timeout falls back.
   */
  appendAsync(atMs, text, { boundary = false, hooks = {}, timeoutMs = 30_000 } = {}) {
    const run = async () => {
      const { report, steps } = this._admit(atMs, text, boundary);
      let step = steps.next();
      while (!step.done) {
        let reply = null;
        if (hooks.summarizer) {
          let timer;
          try {
            reply = await Promise.race([
              Promise.resolve().then(() => hooks.summarizer(step.value)),
              new Promise((_, rej) => { timer = setTimeout(() => rej(new Error('timeout')), timeoutMs); }),
            ]);
          } catch { reply = null; } finally { clearTimeout(timer); }
        }
        step = steps.next(reply);
      }
      this._finishFacts(report, hooks);
      return report;
    };
    const p = this._queue.then(run, run);
    this._queue = p.catch(() => {});
    return p;
  }

  _admit(atMs, text, boundary) {
    if (typeof text !== 'string' || text.length === 0) throw new TemporalError('invalid', 'text');
    if (utf8Len(text) > MAX_EVENT_BYTES) throw new TemporalError('limit', 'event bytes');
    if (!Number.isSafeInteger(atMs) || atMs < 0) throw new TemporalError('invalid', 'at_ms');
    if (this.last_ms !== null && atMs < this.last_ms) throw new TemporalError('clock_regressed');
    const seq = this.next_event++;
    this.last_ms = atMs;
    this.l0.push({ id: `e${seq}`, seq, at_ms: atMs, text, boundary: !!boundary });
    const report = { event_id: `e${seq}`, created: [], facts_upserted: [], _pending: [] };
    return { report, steps: this._consolidate(report) };
  }

  // Generator: yields summarizer requests, receives the reply (string|null).
  *_consolidate(report) {
    const c = this.config;
    const summarize = function* (req) {
      const reply = yield req;
      if (typeof reply === 'string') {
        const t = oneLine(reply);
        if (t) return [clip(t, req.max_chars), 'injected'];
      }
      return [fallbackSummary(req), 'fallback'];
    };
    while (this.l0.length > c.hot_limit) {
      const window = Math.min(c.rollup_chunk, this.l0.length);
      const bi = this.l0.slice(0, window).findIndex((e) => e.boundary);
      const take = bi === -1 ? window : bi + 1;
      const chunk = this.l0.splice(0, take);
      const id = `s1-${this.next_l1++}`;
      const req = { level: 1, items: chunk.map((e) => [e.id, e.text]), max_chars: c.max_summary_chars };
      const [text, method] = yield* summarize(req);
      report._pending.push({ chunk, id });
      const first = chunk[0];
      const last = chunk[chunk.length - 1];
      for (const e of chunk) this.event_archive.set(e.id, e);
      this.l1.push({
        id, level: 1, depth: 0, first_seq: first.seq, last_seq: last.seq,
        first_at_ms: first.at_ms, last_at_ms: last.at_ms, event_count: chunk.length,
        text, children: chunk.map((e) => e.id), method,
      });
      report.created.push(id);
    }
    while (this.l1.length > c.l1_limit) {
      const kids = this.l1.splice(0, c.l2_fanin);
      const id = `s2-${this.next_l2++}`;
      const folded = yield* this._fold(id, kids, summarize);
      this.l2.push(folded);
      report.created.push(id);
    }
    while (this.l2.length > c.l2_limit) {
      const kids = this.l2.splice(0, c.l2_fanin);
      const id = `s2-${this.next_l2++}`;
      const folded = yield* this._fold(id, kids, summarize);
      this.l2.unshift(folded);
      report.created.push(id);
    }
  }

  *_fold(id, kids, summarize) {
    const req = { level: 2, items: kids.map((k) => [k.id, k.text]), max_chars: this.config.max_summary_chars };
    const [text, method] = yield* summarize(req);
    const first = kids[0];
    const last = kids[kids.length - 1];
    const out = {
      id, level: 2,
      depth: Math.max(...kids.map((k) => (k.level === 2 ? k.depth : 0))) + 1,
      first_seq: first.first_seq, last_seq: last.last_seq,
      first_at_ms: first.first_at_ms, last_at_ms: last.last_at_ms,
      event_count: kids.reduce((a, k) => a + k.event_count, 0),
      text, children: kids.map((k) => k.id), method,
    };
    for (const k of kids) this.summary_archive.set(k.id, k);
    return out;
  }

  // The fact hook fires once per L0 -> L1 promotion with the exact events archived.
  _finishFacts(report, hooks) {
    const pending = report._pending;
    delete report._pending;
    if (!hooks.facts) return;
    for (const { chunk, id } of pending) {
      let cands = [];
      try { cands = hooks.facts(chunk.map((e) => ({ ...e }))) ?? []; } catch { cands = []; }
      for (const cand of cands) {
        const key = this._upsertFact(cand, id);
        if (key !== null) report.facts_upserted.push(key);
      }
    }
  }

  _upsertFact(cand, source) {
    const kind = ['fact', 'preference', 'landmark'].includes(cand?.kind) ? cand.kind : null;
    const key = oneLine(String(cand?.key ?? ''));
    const value = oneLine(String(cand?.value ?? ''));
    if (!kind || !key || !value || chars(key).length > MAX_FACT_KEY_CHARS || chars(value).length > MAX_FACT_VALUE_CHARS) return null;
    const fact = { kind, key, value, source };
    const i = this.facts.findIndex((f) => f.key === key);
    if (i >= 0) this.facts[i] = fact;
    else {
      this.facts.push(fact);
      while (this.facts.length > this.config.max_facts) this.archived_facts.push(this.facts.shift());
    }
    return key;
  }

  // ---- archive & drill-down ---------------------------------------------------------
  event(id) { return this.l0.find((e) => e.id === id) ?? this.event_archive.get(id) ?? null; }
  summary(id) {
    return this.l1.find((s) => s.id === id) ?? this.l2.find((s) => s.id === id) ?? this.summary_archive.get(id) ?? null;
  }

  /** Exact original L0 events under a summary (or the event itself), oldest first. */
  eventsFor(id) {
    const out = [];
    // Generated chapters may be arbitrarily deep. Bound work by distinct archive
    // IDs instead of call-stack depth; a repeated link is a cycle or duplicate
    // coverage, neither of which can be produced by consolidation.
    const pending = [id];
    const seen = new Set();
    while (pending.length) {
      const cur = pending.pop();
      if (seen.has(cur)) throw new TemporalError('corrupt', 'repeated link');
      seen.add(cur);
      const s = this.summary(cur);
      if (s) { for (const c of s.children) pending.push(c); continue; }
      const e = this.event(cur);
      if (!e) throw new TemporalError('unknown_id', cur);
      out.push(e);
    }
    return out.sort((a, b) => a.seq - b.seq).map((e) => ({ ...e }));
  }

  /** Live + archived events by inclusive `[from, to]` range and/or case-insensitive keyword. */
  queryEvents({ range = null, keyword = null } = {}) {
    const needle = keyword === null ? null : String(keyword).toLowerCase();
    return [...this.event_archive.values(), ...this.l0]
      .filter((e) => !range || (e.at_ms >= range[0] && e.at_ms <= range[1]))
      .filter((e) => needle === null || e.text.toLowerCase().includes(needle))
      .sort((a, b) => a.seq - b.seq)
      .map((e) => ({ ...e }));
  }

  // ---- render -----------------------------------------------------------------------
  /** `{prefix, facts, hot, full}`; `prefix` = L2 chapters then L1 episodes, byte-stable. */
  render() {
    const line = (s) => `- [${s.id} e${s.first_seq}-e${s.last_seq} t${s.first_at_ms}-t${s.last_at_ms}] ${s.text}\n`;
    let prefix = '';
    if (this.l2.length) prefix += `${L2_HEADER}\n${this.l2.map(line).join('')}`;
    if (this.l1.length) prefix += `${L1_HEADER}\n${this.l1.map(line).join('')}`;
    let facts = '';
    if (this.facts.length) facts = `${FACTS_HEADER}\n${this.facts.map((f) => `- ${f.kind} ${f.key}: ${f.value}\n`).join('')}`;
    let hot = '';
    if (this.l0.length) hot = `${L0_HEADER}\n${this.l0.map((e) => `- [${e.id} t${e.at_ms}] ${e.text}\n`).join('')}`;
    return { prefix, facts, hot, full: prefix + facts + hot };
  }

  // ---- persistence ------------------------------------------------------------------
  toObject() {
    const byKey = (m) => Object.fromEntries([...m.entries()].sort((a, b) => cmp(a[0], b[0])));
    const ev = (e) => ({ id: e.id, seq: e.seq, at_ms: e.at_ms, text: e.text, boundary: e.boundary });
    const sm = (s) => ({
      id: s.id, level: s.level, depth: s.depth, first_seq: s.first_seq, last_seq: s.last_seq,
      first_at_ms: s.first_at_ms, last_at_ms: s.last_at_ms, event_count: s.event_count,
      text: s.text, children: [...s.children], method: s.method,
    });
    const ft = (f) => ({ kind: f.kind, key: f.key, value: f.value, source: f.source });
    const c = this.config;
    return {
      config: {
        hot_limit: c.hot_limit, rollup_chunk: c.rollup_chunk, l1_limit: c.l1_limit,
        l2_fanin: c.l2_fanin, l2_limit: c.l2_limit, max_facts: c.max_facts,
        max_summary_chars: c.max_summary_chars,
      },
      next_event: this.next_event, next_l1: this.next_l1, next_l2: this.next_l2, last_ms: this.last_ms,
      l0: this.l0.map(ev), l1: this.l1.map(sm), l2: this.l2.map(sm),
      facts: this.facts.map(ft), archived_facts: this.archived_facts.map(ft),
      event_archive: Object.fromEntries(Object.entries(byKey(this.event_archive)).map(([k, v]) => [k, ev(v)])),
      summary_archive: Object.fromEntries(Object.entries(byKey(this.summary_archive)).map(([k, v]) => [k, sm(v)])),
    };
  }

  toJSON() { return this.toObject(); }
  serialize() { return JSON.stringify(this.toObject()); }

  static deserialize(json) {
    let o;
    try { o = typeof json === 'string' ? JSON.parse(json) : json; } catch { throw new TemporalError('corrupt', 'parse'); }
    if (!o || typeof o !== 'object') throw new TemporalError('corrupt', 'parse');
    let t;
    try { t = new TemporalTimeline(o.config); } catch { throw new TemporalError('corrupt', 'config'); }
    const arr = (v) => { if (!Array.isArray(v)) throw new TemporalError('corrupt', 'shape'); return v; };
    const map = (v) => { if (!v || typeof v !== 'object') throw new TemporalError('corrupt', 'shape'); return new Map(Object.entries(v)); };
    t.next_event = o.next_event; t.next_l1 = o.next_l1; t.next_l2 = o.next_l2; t.last_ms = o.last_ms ?? null;
    t.l0 = arr(o.l0).map((e) => ({ ...e, boundary: !!e.boundary }));
    t.l1 = arr(o.l1).map((s) => ({ ...s, children: [...arr(s.children)] }));
    t.l2 = arr(o.l2).map((s) => ({ ...s, children: [...arr(s.children)] }));
    t.facts = arr(o.facts).map((f) => ({ ...f, source: f.source ?? '' }));
    t.archived_facts = arr(o.archived_facts).map((f) => ({ ...f, source: f.source ?? '' }));
    t.event_archive = map(o.event_archive);
    t.summary_archive = map(o.summary_archive);
    t.validate();
    return t;
  }

  /** Structural integrity: bounds, unique ids, resolvable links, full event accounting. */
  validate() {
    const bad = (d) => { throw new TemporalError('corrupt', d); };
    for (const k of ['next_event', 'next_l1', 'next_l2']) if (!Number.isInteger(this[k]) || this[k] < 1) bad(k);
    const maxSeq = this.next_event - 1;
    const evIds = new Set();
    for (const e of [...this.l0, ...this.event_archive.values()]) {
      if (!Number.isInteger(e.seq) || e.seq < 1 || e.seq > maxSeq || e.id !== `e${e.seq}` || typeof e.text !== 'string') bad('event id');
      if (evIds.has(e.id)) bad('duplicate event');
      evIds.add(e.id);
    }
    for (const [k, e] of this.event_archive) if (k !== e.id) bad('event key');
    if (this.l0.length + this.event_archive.size !== maxSeq) bad('event accounting');
    for (let i = 1; i < this.l0.length; i++) if (this.l0[i - 1].seq >= this.l0[i].seq) bad('l0 order');
    const c = this.config;
    if (this.l0.length > c.hot_limit || this.l1.length > c.l1_limit || this.l2.length > c.l2_limit) bad('tier bound');
    const sIds = new Set();
    for (const [live, level] of [[this.l1, 1], [this.l2, 2]]) {
      for (const s of live) { if (s.level !== level || sIds.has(s.id)) bad('summary id'); sIds.add(s.id); }
    }
    for (const [k, s] of this.summary_archive) { if (k !== s.id || sIds.has(s.id)) bad('summary id'); sIds.add(s.id); }
    for (const s of [...this.l1, ...this.l2, ...this.summary_archive.values()]) {
      if (!s.children.length) bad('no children');
      for (const ch of s.children) if (!(s.level === 1 ? evIds.has(ch) : sIds.has(ch))) bad('dangling child');
    }
    for (const s of [...this.l1, ...this.l2]) {
      let n;
      try { n = this.eventsFor(s.id).length; } catch { bad('drill'); }
      if (n !== s.event_count) bad('event_count');
    }
    return this;
  }
}

/** Free-function renderer, mirroring Rust `render_timeline`. */
export const renderTimeline = (t) => t.render();

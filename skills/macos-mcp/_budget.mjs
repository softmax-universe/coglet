// Host-side allowances, not claims about an engine's exact heap layout. Charge
// conservative decoded storage before cloning/retaining it; transport decoding
// itself belongs to the embedding transport's frame-size limit.
const exhausted = () => new Error('resource_exhausted');
const limit = n => Number.isSafeInteger(n) && n >= 0;
export class CatalogBudget {
  constructor({ bytes = 64 * 1024 * 1024, nodes = 262144 } = {}) {
    if (!limit(bytes) || !limit(nodes)) throw new Error('invalid_catalog_budget');
    this.bytes = bytes;
    this.nodes = nodes;
  }

  // Transactional: all counters stay untouched if any part of a reservation
  // fails. Walk lazily (no stringify, entries array, or breadth-sized worklist).
  reserve(value, { cursor, projectedNodes = 0 } = {}) {
    if (!limit(projectedNodes)) throw new Error('invalid_catalog_budget');
    let bytes = this.bytes, nodes = this.nodes;
    const charge = (b, n = 0) => {
      if (b > bytes || n > nodes) throw exhausted();
      bytes -= b; nodes -= n;
    };
    const string = s => charge(24 + Math.max(s.length * 2, Buffer.byteLength(s, 'utf8')), 1);
    function* children(v) {
      for (const k in v) if (Object.hasOwn(v, k)) { yield [k, v[k]]; }
    }
    const stack = [];
    const visit = v => {
      charge(32, 1);
      if (typeof v === 'string') string(v);
      else if (v && typeof v === 'object') {
        if (stack.some(frame => frame.value === v) || stack.length >= 64) throw exhausted();
        // Account array capacity even for sparse/non-JSON arrays.
        if (Array.isArray(v)) charge(v.length * 8);
        stack.push({ value: v, iterator: children(v) });
      }
    };
    charge(projectedNodes * 64, projectedNodes);
    visit(value);
    while (stack.length) {
      const next = stack.at(-1).iterator.next();
      if (next.done) { stack.pop(); continue; }
      const [key, child] = next.value;
      charge(16); string(key); visit(child);
    }
    // A next cursor is also retained in the loop-detection Set across pages,
    // independently of the current page's copy.
    if (cursor !== undefined) { charge(32, 1); string(cursor); }
    this.bytes = bytes; this.nodes = nodes;
  }
}

export class Work {
  constructor({ steps = 4096, depth = 64 } = {}) {
    if (!limit(steps) || !limit(depth) || depth > 64) throw new Error('invalid_work_budget');
    this.remaining = steps;
    this.depth = depth;
    this.exhausted = false;
  }
  visit(depth = 0) {
    if (this.exhausted || depth > this.depth || this.remaining === 0) {
      this.exhausted = true;
      throw exhausted();
    }
    this.remaining--;
  }
}

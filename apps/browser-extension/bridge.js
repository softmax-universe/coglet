// Native-port-only adapter. No web page or external-extension message entry point.
export class BridgeError extends Error {
  constructor(code, message = code) { super(message); this.code = code; }
}
export function assert(ok, code = 'invalid_argument', message) {
  if (!ok) throw new BridgeError(code, message);
}
export function originOf(url) {
  try {
    const u = new URL(url);
    assert(['https:', 'http:'].includes(u.protocol) && !u.username && !u.password,
      'permission_denied');
    return u.origin;
  } catch { throw new BridgeError('permission_denied', 'disallowed URL'); }
}
export function allowedURL(url, policy) {
  const origin = originOf(url);
  assert(policy.allowed_origins?.includes(origin) && !policy.blocked_origins?.includes(origin),
    'permission_denied', 'origin not allowed');
  return origin;
}
// Catalog text limits count UTF-8 bytes, not UTF-16 code units.
export function boundedText(text, bytes) {
  const buffer = new TextEncoder().encode(text);
  let end = Math.min(bytes, buffer.length);
  while (end < buffer.length && end > 0 && (buffer[end] & 0xc0) === 0x80) end--;
  return new TextDecoder('utf-8', {fatal: true}).decode(buffer.subarray(0, end));
}
export function cleanURL(url) {
  const u = new URL(url); u.username = ''; u.password = ''; u.hash = '';
  // No query-string values enter snapshots, events, or tab listings.
  u.search = ''; return boundedText(u.href, 2048);
}
export class BrowserBridge {
  constructor(api, send, dom, store = null) {
    this.api = api; this.send = send; this.dom = dom;
    this.tasks = new Map(); this.tabs = new Map(); this.nonces = new Map(); this.intents = new Map();
    this.epoch = 0; this.stopped = false; this.pending = new Set();
    this.store = store; this.writes = Promise.resolve(); this.storageFailed = false;
    this.viewEpoch = 0;
    this.joins = new Map(); this.commits = new Map(); this.begins = new Map();
    // Observation-only custody is deliberately volatile. A worker/connection
    // loss drops it; restoring cleanup state must never restore permission.
    this.observers = new Map();
    this.observerGeneration = 0;
    this.observationBlocked = false;
  }
  // session storage survives worker suspension, not a browser-session restart.
  // Tab IDs are unique within that session; never infer ownership from a URL,
  // group title, persistent local storage, or a page-provided message.
  persist() {
    if (!this.store) return Promise.resolve();
    const value = {version: 1, tasks: [...this.tasks.values()].map(({id, label, group, ended}) => ({id, label, group, ended: !!ended})),
      intents: [...this.intents].map(([token, s]) => ({token, ...s})),
      tabs: [...this.tabs].map(([id, s]) => ({id, task: s.task, owned: s.owned,
        nav: s.nav, keep: s.keep || false, window: s.window, group: s.group,
        ...(s.scratch ? {scratch: s.scratch} : {}),
        ...(s.joining ? {joining: true} : {}),
        ...(s.reclaimed ? {reclaimed: true} : {}),
        ...(s.relinquished ? {relinquished: true} : {}),
        previousGroup: s.previousGroup ?? -1}))};
    this.writes = this.writes.then(() => this.store.save(value)).catch(() => {
      this.storageFailed = true; this.stopped = true; this.epoch++; this.nonces.clear();
      throw new BridgeError('unavailable', 'session ownership storage failed');
    });
    return this.writes;
  }
  async restore() {
    this.stopped = true;
    if (!this.store) return;
    const saved = await this.store.load();
    if (!saved) return;
    assert(saved.version === 1 && Array.isArray(saved.tabs) && saved.tabs.length <= 128 &&
      Array.isArray(saved.tasks) && saved.tasks.length <= 128 &&
      (saved.intents === undefined || Array.isArray(saved.intents) && saved.intents.length <= 128), 'unavailable');
    for (const t of saved.tasks) {
      if (!(t && typeof t.id === 'string' && t.id.length > 0 && t.id.length <= 256 &&
        typeof t.label === 'string' && t.label.length <= 64 &&
        (t.group === null || Number.isSafeInteger(t.group)))) continue;
      this.tasks.set(t.id, {id: t.id, label: t.label, group: t.group, ended: t.ended === true, suspended: true});
    }
    for (const s of saved.tabs) {
      if (!(s && Number.isSafeInteger(s.id) && s.id >= 0 && this.tasks.has(s.task) &&
        typeof s.owned === 'boolean' && Number.isSafeInteger(s.nav) && s.nav >= 0 &&
        Number.isSafeInteger(s.window) && Number.isSafeInteger(s.group) &&
        Number.isSafeInteger(s.previousGroup) && [false, 'result', 'waiting'].includes(s.keep))) continue;
      let tab;
      try { tab = await this.api.tabs.get(s.id); } catch { await this.fenceMutating(s.id, true); continue; }
      if (s.relinquished) { await this.fenceMutating(s.id, true); continue; }
      const unfinished = s.owned && s.group === -1 && typeof s.scratch === 'string' &&
        tab.url === this.api.runtime.getURL('scratch.html') + '#' + s.scratch;
      const unfinishedJoin = !s.owned && s.joining === true;
      // A user moving a tab out of our group relinquishes it, not reclaims it.
      if (tab.windowId !== s.window || !unfinished && !unfinishedJoin && (tab.groupId !== s.group || s.group < 0 && !s.owned)) {
        await this.fenceMutating(s.id, true); continue;
      }
      this.tabs.set(s.id, {...s, group: tab.groupId, nav: s.nav + 1, suspended: true, policy: {}});
      await this.fenceMutating(s.id, false);
      await this.dom(s.id, {op: 'stop'}).catch(() => {});
    }
    for (const s of saved.intents || []) {
      if (!s || !/^[0-9a-f-]{36}$/.test(s.token) || !this.tasks.has(s.task) || !Number.isSafeInteger(s.window)) continue;
      const url = this.api.runtime.getURL('scratch.html') + '#' + s.token;
      // A write-ahead random nonce names an extension-owned blank page, never a
      // signed-in user URL. This covers worker death inside tabs.create itself.
      for (const tab of await this.api.tabs.query({windowId: s.window})) {
        if (tab.url !== url || this.tabs.has(tab.id)) continue;
        this.tabs.set(tab.id, {task: s.task, owned: true, nav: 1, keep: false,
          window: tab.windowId, group: tab.groupId, previousGroup: -1, suspended: true, policy: {}});
        await this.fenceMutating(tab.id, false);
      }
    }
    // An ended task must only resume cleanup, never regain execution authority.
    const cleanup = await Promise.allSettled([...this.tasks.values()].filter(t => t.ended).map(t => this.finish(t)));
    assert(cleanup.every(r => r.status === 'fulfilled'), 'unavailable', 'recovered cleanup incomplete');
    await this.persist();
  }
  viewChanged() { this.viewEpoch++; }
  async removed(id) {
    this.viewChanged(); this.tabs.delete(id); this.observers.delete(id); this.nonces.clear();
    await this.fenceMutating(id, true); await this.persist();
  }
  async stop(reason = 'user_toolbar_stop', notify = true) {
    // Synchronous revocation precedes every await, including an outstanding consent.
    this.stopped = true; this.epoch++; this.nonces.clear();
    if (reason === 'user_toolbar_stop' || reason === 'extension_disconnected') this.observationBlocked = true;
    this.observers.clear();
    for (const t of this.tasks.values()) t.suspended = true;
    for (const s of this.tabs.values()) s.suspended = true;
    for (const abort of this.pending) abort();
    this.pending.clear();
    if (notify) {
      this.send({type: 'kill', reason});
      this.send({type: 'event', operation: 'browser.stopped', payload: {reason}});
    }
    await Promise.allSettled([...this.tabs.keys()].map(id => this.dom(id, {op: 'stop'})));
  }
  async run(message) {
    const {id, operation: op, args: a = {}, context: ctx} = message;
    if (message.type === 'kill') { await this.stop('browser_closed', false); return; }
    const epoch = this.epoch;
    let rejectStop;
    const cancelled = new Promise((_, reject) => {
      rejectStop = () => reject(new BridgeError('cancelled'));
      this.pending.add(rejectStop);
    });
    try {
      const result = await Promise.race([this.dispatch(op, a, ctx, epoch), cancelled]);
      assert(epoch === this.epoch, 'cancelled');
      this.send({id, result});
    } catch (e) {
      this.send({id, error: {code: e.code || 'internal', message: e.code ? boundedText(e.message, 256) : 'browser operation failed'}});
    } finally { this.pending.delete(rejectStop); }
  }
  live(epoch) { assert(epoch === this.epoch && !this.stopped && !this.storageFailed, 'cancelled'); }
  liveTask(task, epoch) {
    this.live(epoch); assert(this.tasks.get(task.id) === task && !task.ended && !task.suspended, 'cancelled', 'task ended');
  }
  async executionEffect(task, effect) {
    // Track physical DOM effects, not just their logical receipts. A delayed
    // batch step (including ref-free scroll/keys) or target preparation must
    // settle under Stop before begin/cleanup can publish successor custody.
    let complete;
    const pending = new Promise(resolve => { complete = resolve; });
    if (!this.commits.has(task)) this.commits.set(task, new Set());
    this.commits.get(task).add(pending);
    try { return await effect(); }
    finally {
      this.commits.get(task)?.delete(pending);
      if (this.commits.get(task)?.size === 0) this.commits.delete(task);
      complete();
    }
  }
  consentCurrent(task, state, id, ctx, epoch, generation, seq) {
    return epoch === this.epoch && !this.stopped && !this.storageFailed &&
      this.tasks.get(task.id) === task && !task.ended && !task.suspended &&
      task.generation === generation && this.tabs.get(id) === state &&
      !state.suspended && state.nav === seq && state.policy?.observation_scope === ctx.observation_scope;
  }
  pruneTask(task) {
    if (task.ended && this.tasks.get(task.id) === task &&
        ![...this.tabs.values(), ...this.intents.values()].some(s => s.task === task.id)) this.tasks.delete(task.id);
  }
  async settle(id, epoch, timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    let tab = await this.api.tabs.get(id);
    while (tab.status && tab.status !== 'complete' && Date.now() < deadline) {
      this.live(epoch);
      await new Promise(r => setTimeout(r, 50));
      tab = await this.api.tabs.get(id);
    }
    this.live(epoch);
    assert(!tab.status || tab.status === 'complete', 'deadline_exceeded', 'page did not finish loading');
    return tab;
  }
  async fenceMutating(tabId, allow) {
    const dnr = this.api.declarativeNetRequest;
    assert(dnr?.updateSessionRules, 'unavailable', 'network barrier unavailable');
    // Tab IDs are session-unique. Never modulo them into colliding rule IDs.
    assert(Number.isInteger(tabId) && tabId >= 0 && tabId < 2147483647, 'unavailable');
    const ruleId = tabId + 1;
    const removeRuleIds = [ruleId];
    const resourceTypes = Object.values(dnr.ResourceType || {});
    assert(allow || (resourceTypes.includes('main_frame') && resourceTypes.includes('ping')), 'unavailable', 'network request types unavailable');
    const addRules = allow ? [] : [{
      id: ruleId, priority: 1, action: {type: 'block'},
      // Derive the complete enum from Chromium, not a fixed positive subset:
      // sendBeacon/<a ping> are ping, CSP reports are csp_report, and even an
      // empty excludedResourceTypes defaults to exempting main_frame in Chrome.
      condition: {tabIds: [tabId], requestMethods: ['post', 'put', 'delete', 'patch'], resourceTypes}
    }];
    try { await dnr.updateSessionRules({removeRuleIds, addRules}); }
    catch { throw new BridgeError('permission_denied', 'network barrier installation failed'); }
  }
  task(ctx) {
    assert(ctx && typeof ctx.task_id === 'string' && ctx.task_id.length > 0);
    let t = this.tasks.get(ctx.task_id);
    if (!t) { assert(this.tasks.size < 128, 'unavailable'); t = {id: ctx.task_id, label: boundedText(ctx.task_label || 'Softmax task', 64), group: null, suspended: true}; this.tasks.set(t.id, t); }
    return t;
  }
  async tab(id, task, ctx, resuming = false) {
    const owned = this.tabs.get(id);
    assert(owned?.task === task.id, 'permission_denied', 'tab is not part of this task');
    assert(resuming || !owned.suspended, 'cancelled', 'native task.begin required after restart or Stop');
    const tab = await this.api.tabs.get(id);
    assert(await this.retainedCustody(id, owned, tab), 'permission_denied', 'waiting tab moved');
    allowedURL(tab.url, ctx);
    return tab;
  }
  async retainedCustody(id, state, tab) {
    if (!state.reclaimed) return true;
    if (this.tabs.get(id) !== state) return false;
    if (!state.relinquished && tab.windowId === state.window && tab.groupId === state.group) return true;
    // A person's movement relinquishes custody permanently. Keep only retryable
    // network cleanup if releasing the barrier fails; never delete this tab.
    state.relinquished = true; state.suspended = true;
    await this.persist();
    await this.fenceMutating(id, true);
    this.tabs.delete(id); await this.persist();
    return false;
  }
  async snapshot(id, ctx, options = {}) {
    const state = this.tabs.get(id);
    const seq = state.nav;
    const tab = await this.api.tabs.get(id); allowedURL(tab.url, ctx);
    const result = await this.dom(id, {op: 'snapshot', nav_seq: seq, ...options});
    assert(state.nav === seq, 'conflict', 'page navigated');
    return {tab_id: id, nav_seq: seq, url: cleanURL(tab.url), title: boundedText(tab.title || '', 256), ...result};
  }
  async navigated(id, url, documentId, ready) {
    // Called directly by Chromium's listener, BEFORE its readiness await. Pin
    // identity/scope and invalidate refs/consent in that same synchronous turn.
    // Deferring this call via ready.then could relabel an old URL with a fresh
    // native scope, or admit a stale ref/consent before nav_seq advances.
    const observer = this.observers.get(id);
    if (observer) {
      const seq = ++observer.nav;
      const current = () => this.observers.get(id) === observer && !this.storageFailed &&
        this.epoch === observer.epoch && observer.nav === seq;
      if (ready) await ready;
      if (!current()) return;
      let tab;
      try { tab = await this.api.tabs.get(id); } catch { if (current()) this.observers.delete(id); return; }
      if (!current()) return;
      if (tab.windowId !== observer.window || tab.groupId !== observer.group) {
        this.observers.delete(id); return; // Person moved it: relinquish, never reclaim.
      }
      try { allowedURL(url, observer.policy); } catch { return; }
      this.send({type: 'event', operation: 'browser.navigated', observation_scope: observer.policy.observation_scope,
        payload: {tab_id: id, nav_seq: seq, url: cleanURL(url)}});
      return; // Never inject, resume, fence POSTs, or inspect DOM while waiting.
    }
    const state = this.tabs.get(id); if (!state) return;
    const scope = state.policy?.observation_scope;
    const task = this.tasks.get(state.task);
    const epoch = this.epoch;
    const seq = ++state.nav; this.nonces.clear(); this.viewChanged();
    const current = () => this.tabs.get(id) === state && this.tasks.get(state.task) === task && task &&
      !task.ended && !task.suspended && !state.suspended && !this.stopped && epoch === this.epoch &&
      state.nav === seq && state.policy?.observation_scope === scope;
    if (ready) await ready;
    if (!current()) return;
    await this.persist();
    // Neither readiness nor storage may transfer this observation to a new
    // task/turn. Check BEFORE even a document-pinned Stop on a blocked origin.
    if (!current()) return;
    try { allowedURL(url, state.policy); }
    catch { await this.dom(id, {op: 'stop'}, documentId, current).catch(() => {}); return; }
    // The scope is private metadata, never guest CBOR authority.
    if (!/^[0-9a-f]{32}$/.test(scope || '')) return;
    this.send({type: 'event', operation: 'browser.navigated', observation_scope: scope,
      payload: {tab_id: id, nav_seq: seq, url: cleanURL(url)}});
  }
  async groupTab(id, task, epoch) {
    this.liveTask(task, epoch);
    try { return await this.api.tabs.group({tabIds: [id], ...(task.group !== null ? {groupId: task.group} : {})}); }
    catch (e) {
      // Chromium destroys an empty group immediately. A vanished group can be
      // replaced, but never use an error as permission to group after task end.
      this.liveTask(task, epoch);
      if (task.group === null) throw e;
      let exists = true;
      try { await this.api.tabGroups.get(task.group); } catch { exists = false; }
      if (exists) throw e;
      this.liveTask(task, epoch); task.group = null;
      return this.api.tabs.group({tabIds: [id]});
    }
  }
  async cleanupAll() {
    this.observationBlocked = true; this.observerGeneration++; this.observers.clear();
    // Disconnect/worker loss ends the native turn. No authenticated reconnect
    // may inherit orphaned control or leave a user's joined tab POST-blocked.
    const cleanup = await Promise.allSettled([...this.tasks.values()].map(task => this.finish(task)));
    assert(cleanup.every(r => r.status === 'fulfilled'), 'unavailable', 'task cleanup incomplete');
  }
  finish(task, observationPolicy) {
    // Multiple task.end/disconnect/recovery paths share one cleanup operation.
    if (task.finishing) return task.finishing;
    const finishing = this.finishTask(task, observationPolicy);
    task.finishing = finishing;
    return finishing.finally(() => { if (task.finishing === finishing) delete task.finishing; });
  }
  async finishTask(task, observationPolicy) {
    const epoch = this.epoch;
    const observerGeneration = this.observerGeneration;
    task.ended = true; task.suspended = true;
    // Write the terminal intent BEFORE any cleanup that a worker death can cut short.
    await this.persist();
    await Promise.allSettled([...this.tabs].filter(([, s]) => s.task === task.id)
      .map(([id]) => this.dom(id, {op: 'stop'})));
    // Late DOM effects must settle under Stop before cleanup releases custody;
    // a commit must also restore its network fence before cleanup removes it.
    await Promise.allSettled([...(this.commits.get(task) || [])]);
    // Resume can still have a DNR installation or DOM injection in flight after
    // Stop has revoked the epoch. Drain it before releasing cleanup custody;
    // otherwise the late effect can block/resume an already relinquished tab.
    if (this.begins.has(task)) await this.begins.get(task);
    // Once grouping starts, wait for its browser callback before restoring the
    // original user group. It must never complete after restoration/retirement.
    await Promise.allSettled([...(this.joins.get(task) || [])]);
    let failed = false;
    for (const [id, s] of this.tabs) {
      if (s.task !== task.id) continue;
      s.suspended = true;
      await this.dom(id, {op: 'stop'}).catch(() => {});
      try {
        if (s.reclaimed && !await this.retainedCustody(id, s, await this.api.tabs.get(id))) continue;
        if (s.owned && !s.keep) await this.api.tabs.remove(id);
        else if (!s.owned) {
          try {
            if (s.previousGroup >= 0) await this.api.tabs.group({tabIds: [id], groupId: s.previousGroup});
            else await this.api.tabs.ungroup([id]);
          } catch { await this.api.tabs.ungroup([id]); }
        }
        await this.fenceMutating(id, true);
        // Native task.end must provide a NEW scope, distinct from execution.
        // No actions/nonces/network restrictions survive in this read-only map.
        if (s.owned && s.keep === 'waiting' && epoch === this.epoch &&
            observerGeneration === this.observerGeneration && !this.observationBlocked && !this.storageFailed &&
            /^[0-9a-f]{32}$/.test(observationPolicy?.observation_scope || '') &&
            observationPolicy.observation_scope !== s.policy?.observation_scope) {
          this.observers.set(id, {...s, policy: observationPolicy, epoch});
        }
        this.tabs.delete(id);
      } catch { failed = true; } // Keep failed cleanup in session storage for retry.
    }
    // Preserve create intents until the callback removes the blank tab or records
    // its ID. Worker death during task.end must not erase cleanup ownership.
    this.pruneTask(task); this.nonces.clear(); await this.persist();
    assert(!failed, 'unavailable', 'task cleanup incomplete'); return {};
  }
  async dispatch(op, a, ctx, epoch) {
    // A fixed read must not create/resume a task or undo toolbar Stop. An
    // initial read has no task tabs, and ended tasks have no control custody.
    if (op === 'browser.tabs') {
      assert(epoch === this.epoch && !this.storageFailed, 'cancelled');
      assert(ctx && typeof ctx.task_id === 'string' && ctx.task_id.length > 0);
      // Native task-end revokes with Kill before cleanup. Reading the next
      // turn's empty list must not require task.begin or undo that revocation.
      if (this.stopped) return {connected: true, browser: 'Chromium', tabs: []};
      this.live(epoch);
      const task = this.tasks.get(ctx.task_id);
      const result = [];
      const observing = task && !task.ended && !task.suspended;
      if (observing) {
        for (const [id, s] of this.tabs) {
          if (s.task !== task.id) continue;
          try {
            const t = await this.tab(id, task, ctx);
            this.liveTask(task, epoch);
            result.push({tab_id: id, url: cleanURL(t.url), title: boundedText(t.title || '', 256), active: !!t.active,
              ...(t.groupId >= 0 ? {group_id: t.groupId} : {}), owned: s.owned});
          } catch { /* background or denied tabs are not disclosed */ }
        }
      }
      this.live(epoch);
      if (observing) this.liveTask(task, epoch);
      return {connected: true, browser: 'Chromium', tabs: result.slice(0, 128)};
    }
    const task = this.task(ctx);
    if (op === 'task.end') return this.finish(task, ctx);
    if (op === 'task.begin') {
      assert(!task.ended, 'cancelled', 'previous turn is still cleaning up');
      assert(!this.begins.has(task), 'cancelled', 'previous begin is still settling');
      // Register synchronously, before any browser/storage await. Stop remains
      // outside this drain; only final cleanup must await physical completion.
      let complete;
      const beginning = new Promise(r => { complete = r; });
      this.begins.set(task, beginning);
      task.generation = (task.generation || 0) + 1;
      // Begin is atomic per task: another task's begin cannot publish a partial
      // resume after a later tab fails validation or content-script injection.
      task.suspended = true;
      // Consume observation custody synchronously. No delayed old navigation can
      // become a fresh execution event. Validate actual browser ownership and
      // current policy before installing barriers or resuming any executor.
      const retained = [...this.observers].filter(([, s]) => s.task === task.id);
      for (const [id] of retained) this.observers.delete(id);
      const states = [...this.tabs].filter(([, state]) => state.task === task.id);
      const current = () => assert(epoch === this.epoch && !this.storageFailed &&
        this.tasks.get(task.id) === task && !task.ended, 'cancelled');
      try {
        current();
        // Revoke isolated-world prepared tokens BEFORE draining delayed final
        // invocations. A generation check cannot retract executeScript already
        // dispatched. Never publish successor control while a previous batch or
        // consent effect can still execute or restore/remove its network barrier.
        await Promise.all(states.map(([id]) => this.dom(id, {op: 'stop'}))); current();
        await Promise.allSettled([...(this.commits.get(task) || [])]); current();
        const reclaimed = [];
        for (const [id, state] of retained) {
          const tab = await this.api.tabs.get(id); current();
          assert(tab.windowId === state.window && tab.groupId === state.group, 'permission_denied', 'waiting tab moved');
          allowedURL(tab.url, ctx);
          reclaimed.push([id, {...state, keep: false, policy: ctx, suspended: true, reclaimed: true}]);
        }
        // All-or-none ownership publication, after every retained tab validates.
        for (const [id, state] of reclaimed) { this.tabs.set(id, state); states.push([id, state]); }
        // DNR rules outlive an MV3 worker. Write cleanup custody BEFORE the
        // first rule or executor effect, so interruption cannot orphan a block.
        await this.persist(); current();
        for (const [id] of states) { await this.tab(id, task, ctx, true); current(); }
        for (const [id, state] of states) {
          state.policy = ctx;
          await this.fenceMutating(id, false); current();
          await this.tab(id, task, ctx, true); current();
          await this.dom(id, {op: 'resume'}); current();
          await this.tab(id, task, ctx, true); current();
        }
        await this.persist(); current();
        for (const [, state] of states) state.suspended = false;
        task.suspended = false; this.stopped = false; this.observationBlocked = false; return {};
      } catch (e) {
        for (const [, state] of states) state.suspended = true;
        await Promise.allSettled(states.map(([id]) => this.dom(id, {op: 'stop'})));
        throw e;
      } finally {
        if (this.begins.get(task) === beginning) this.begins.delete(task);
        complete();
      }
    }
    this.liveTask(task, epoch);
    if (op === 'browser.open') {
      allowedURL(a.url, ctx);
      let tab;
      if (a.tab_id !== undefined) {
        assert(this.tabs.get(a.tab_id)?.owned, 'permission_denied', 'cannot navigate a joined user tab');
        await this.tab(a.tab_id, task, ctx); this.liveTask(task, epoch);
        tab = await this.api.tabs.update(a.tab_id, {url: a.url});
      } else {
        assert(this.tabs.size + this.observers.size < 128, 'unavailable');
        const [active] = await this.api.tabs.query({active: true, lastFocusedWindow: true});
        assert(active, 'unavailable', 'no active browser window'); this.liveTask(task, epoch);
        const token = crypto.randomUUID();
        this.intents.set(token, {task: task.id, window: active.windowId});
        try {
          await this.persist(); this.liveTask(task, epoch);
          tab = await this.api.tabs.create({url: this.api.runtime.getURL('scratch.html') + '#' + token,
            active: false, windowId: active.windowId, index: active.index + 1});
        } catch (e) {
          this.intents.delete(token); this.pruneTask(task); await this.persist(); throw e;
        }
        try { this.liveTask(task, epoch); }
        catch (e) {
          await this.api.tabs.remove(tab.id); this.intents.delete(token); this.pruneTask(task);
          await this.persist(); throw e;
        }
        // Record ownership immediately, even if group creation or Stop races.
        this.tabs.set(tab.id, {task: task.id, owned: true, nav: 0, keep: false, policy: ctx,
          window: tab.windowId, group: -1, scratch: token});
        this.intents.delete(token);
        await this.persist();
        await this.fenceMutating(tab.id, false);
        try {
          this.liveTask(task, epoch);
          task.group = await this.groupTab(tab.id, task, epoch);
          this.tabs.get(tab.id).group = task.group; await this.persist();
          await this.api.tabGroups.update(task.group, {title: task.label, color: 'blue', collapsed: false});
          this.liveTask(task, epoch);
          tab = await this.api.tabs.update(tab.id, {url: a.url});
        } catch (e) {
          try { await this.api.tabs.remove(tab.id); this.tabs.delete(tab.id); await this.fenceMutating(tab.id, true); }
          finally { await this.persist(); }
          throw e;
        }
      }
      try {
        const settled = await this.settle(tab.id, epoch);
        assert(originOf(settled.url) === originOf(tab.url), 'conflict', 'origin changed while loading');
        return await this.snapshot(tab.id, ctx, {max_nodes: 128});
      } catch (e) {
        // A failed wait (including a redirect rejected by snapshot) must not
        // strand a session rule. Revoke execution before releasing the barrier;
        // only a fresh native begin may reinstall it and resume this tab.
        const state = this.tabs.get(tab.id);
        if (state) state.suspended = true;
        await this.dom(tab.id, {op: 'stop'}).catch(() => {});
        await this.fenceMutating(tab.id, true);
        throw e;
      }
    }
    // Joining a user tab is HOST ONLY, never accepted as a browser.open shortcut.
    if (op === 'task.join_active') {
      const [tab] = await this.api.tabs.query({active: true, lastFocusedWindow: true});
      this.liveTask(task, epoch);
      assert(tab && !this.tabs.has(tab.id), 'permission_denied'); allowedURL(tab.url, ctx);
      assert(this.tabs.size < 128, 'unavailable');
      const state = {task: task.id, owned: false, nav: 0, previousGroup: tab.groupId, policy: ctx,
        window: tab.windowId, group: tab.groupId, joining: true};
      this.tabs.set(tab.id, state);
      let complete;
      const joining = new Promise(r => { complete = r; });
      if (!this.joins.has(task)) this.joins.set(task, new Set());
      this.joins.get(task).add(joining);
      try {
        await this.persist(); this.liveTask(task, epoch);
        await this.fenceMutating(tab.id, false); this.liveTask(task, epoch);
        task.group = await this.groupTab(tab.id, task, epoch);
        state.group = task.group; state.joining = false; await this.persist(); this.liveTask(task, epoch);
        await this.api.tabGroups.update(task.group, {title: task.label, color: 'blue'}); this.liveTask(task, epoch);
        return {};
      } finally {
        this.joins.get(task)?.delete(joining);
        if (this.joins.get(task)?.size === 0) this.joins.delete(task);
        complete();
      }
    }
    const taskGeneration = task.generation;
    const tab = await this.tab(a.tab_id, task, ctx); this.liveTask(task, epoch);
    assert(task.generation === taskGeneration, 'cancelled', 'native begin replaced command');
    const state = this.tabs.get(tab.id);
    state.policy = ctx;
    if (op === 'browser.keep') {
      assert(state.owned, 'permission_denied'); assert(['result', 'waiting'].includes(a.why)); state.keep = a.why; await this.persist(); return {};
    }
    if (op === 'browser.close') {
      assert(state.owned, 'permission_denied', 'never close a user tab');
      await this.api.tabs.remove(tab.id); this.tabs.delete(tab.id); await this.fenceMutating(tab.id, true); await this.persist(); return {};
    }
    if (op === 'browser.snapshot') {
      assert(Number.isInteger(a.max_nodes) && a.max_nodes >= 32 && a.max_nodes <= 512);
      return this.snapshot(tab.id, ctx, a);
    }
    if (op === 'browser.extract') {
      assert(['article', 'tables', 'links'].includes(a.mode));
      assert(Number.isInteger(a.max_bytes) && a.max_bytes >= 1024 && a.max_bytes <= 65536);
      const seq = state.nav;
      const r = await this.dom(tab.id, {op: 'extract', ...a, nav_seq: seq});
      assert(seq === state.nav, 'conflict'); return {tab_id: tab.id, nav_seq: seq, ...r};
    }
    if (op === 'browser.batch') return this.executionEffect(task, async () => {
      assert(Array.isArray(a.steps) && a.steps.length >= 1 && a.steps.length <= 20);
      assert(a.nav_seq === state.nav, 'conflict', 'stale nav_seq');
      let completed = 0, stop = 'done';
      for (const step of a.steps) {
        this.liveTask(task, epoch); if (a.nav_seq !== state.nav) { stop = 'navigated'; break; }
        try {
          await this.dom(tab.id, {op: 'step', step, nav_seq: a.nav_seq,
            sensitive_origin: ctx.sensitive_origins?.includes(originOf(tab.url)) || false});
          this.liveTask(task, epoch); completed++;
        } catch (e) {
          if (e.code === 'cancelled') throw e;
          stop = e.code === 'dialog' ? 'dialog' : (e.code === 'conflict' ? 'navigated' : 'error');
          break;
        }
      }
      const snapshot = await this.snapshot(tab.id, ctx, {max_nodes: 128});
      return {tab_id: tab.id, nav_seq: state.nav, completed, stop, snapshot};
    });
    if (op === 'browser.prepare_commit') return this.executionEffect(task, async () => {
      assert(a.nav_seq === state.nav, 'conflict');
      const seq = a.nav_seq;
      const authorized = () => this.consentCurrent(task, state, tab.id, ctx, epoch, taskGeneration, seq);
      const resolved = await this.dom(tab.id, {op: 'prepare', step: a.step, nav_seq: seq}, undefined, authorized);
      this.liveTask(task, epoch);
      assert(task.generation === taskGeneration && this.tabs.get(tab.id) === state, 'cancelled');
      assert(state.nav === seq, 'conflict');
      assert(authorized(), 'cancelled');
      const nonce = crypto.randomUUID();
      this.nonces.set(nonce, {tab: tab.id, nav: seq, epoch, generation: taskGeneration,
        scope: ctx.observation_scope, task: task.id, step: JSON.stringify(a.step), resolved, expires: Date.now() + 60000});
      return {origin: originOf(tab.url), target: resolved.target, action: a.step.kind, nonce, nav_seq: seq};
    });
    if (op === 'browser.commit') {
      const n = this.nonces.get(a.authorization_nonce); this.nonces.delete(a.authorization_nonce);
      assert(n && n.task === task.id && n.tab === tab.id && n.nav === state.nav && n.nav === a.nav_seq &&
        n.epoch === epoch && n.generation === taskGeneration && n.scope === ctx.observation_scope &&
        n.expires > Date.now() && n.step === JSON.stringify(a.step), 'permission_denied', 'native consent required');
      const authorized = () => this.consentCurrent(task, state, tab.id, ctx, epoch, taskGeneration, n.nav);
      let complete;
      const committing = new Promise(resolve => { complete = resolve; });
      if (!this.commits.has(task)) this.commits.set(task, new Set());
      this.commits.get(task).add(committing);
      try {
        await this.fenceMutating(tab.id, true);
        this.liveTask(task, epoch);
        assert(task.generation === taskGeneration && this.tabs.get(tab.id) === state, 'cancelled');
        assert(state.nav === n.nav, 'conflict');
        assert(authorized(), 'cancelled');
        // Never substitute the current navigation for the one the person approved.
        // The executor rechecks this fence across frame lookup and file injection.
        await this.dom(tab.id, {op: 'commit', step: a.step, nav_seq: n.nav, resolved: n.resolved}, undefined, authorized);
      } finally {
        try { await this.fenceMutating(tab.id, false); }
        finally {
          this.commits.get(task)?.delete(committing);
          if (this.commits.get(task)?.size === 0) this.commits.delete(task);
          complete();
        }
      }
      this.liveTask(task, epoch);
      assert(task.generation === taskGeneration, 'cancelled', 'native begin replaced consent');
      const current = await this.api.tabs.get(tab.id); allowedURL(current.url, ctx);
      return {tab_id: tab.id, nav_seq: state.nav, url: cleanURL(current.url)};
    }
    if (op === 'browser.screenshot') {
      // captureVisibleTab is never allowed to accidentally capture another user tab.
      assert(tab.active, 'permission_denied', 'activate the task tab before screenshot');
      const view = this.viewEpoch, nav = state.nav;
      const check = await this.dom(tab.id, {op: 'screenshot_check'}); this.liveTask(task, epoch);
      assert(typeof check.token === 'string' && check.token.length > 0, 'unavailable', 'screenshot fence token missing');
      const [active] = await this.api.tabs.query({active: true, windowId: tab.windowId});
      assert(active?.id === tab.id, 'conflict');
      const dataURL = await this.api.tabs.captureVisibleTab(tab.windowId, {format: 'png'}); this.liveTask(task, epoch);
      const [after] = await this.api.tabs.query({active: true, windowId: tab.windowId});
      assert(after?.id === tab.id && tab.url === after.url && nav === state.nav && view === this.viewEpoch, 'conflict');
      await this.dom(tab.id, {op: 'screenshot_check', token: check.token}); this.liveTask(task, epoch);
      assert(nav === state.nav && view === this.viewEpoch, 'conflict');
      // The only raw-pixel route is private native messaging, never a guest result.
      return {__privateFrame: dataURL};
    }
    throw new BridgeError('unsupported', 'unknown browser operation');
  }
}

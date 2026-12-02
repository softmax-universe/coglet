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
export function cleanURL(url) {
  const u = new URL(url); u.username = ''; u.password = ''; u.hash = '';
  // No query-string values enter snapshots, events, or tab listings.
  u.search = ''; return u.href.slice(0, 2048);
}
export class BrowserBridge {
  constructor(api, send, dom) {
    this.api = api; this.send = send; this.dom = dom;
    this.tasks = new Map(); this.tabs = new Map(); this.nonces = new Map();
    this.epoch = 0; this.stopped = false; this.pending = new Set();
  }
  async stop(reason = 'user_toolbar_stop', notify = true) {
    // Synchronous revocation precedes every await, including an outstanding consent.
    this.stopped = true; this.epoch++; this.nonces.clear();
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
      this.send({id, error: {code: e.code || 'internal', message: e.code ? e.message.slice(0, 256) : 'browser operation failed'}});
    } finally { this.pending.delete(rejectStop); }
  }
  live(epoch) { assert(epoch === this.epoch && !this.stopped, 'cancelled'); }
  async settle(id, epoch, timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    let tab = await this.api.tabs.get(id);
    while (tab.status && tab.status !== 'complete' && Date.now() < deadline) {
      this.live(epoch);
      await new Promise(r => setTimeout(r, 50));
      tab = await this.api.tabs.get(id);
    }
    this.live(epoch);
    return tab;
  }
  async fenceMutating(tabId, allow) {
    const dnr = this.api.declarativeNetRequest;
    if (!dnr?.updateSessionRules) return;
    const ruleId = 10_000 + (tabId % 1_000_000);
    const removeRuleIds = [ruleId];
    const addRules = allow ? [] : [{
      id: ruleId, priority: 1, action: {type: 'block'},
      condition: {tabIds: [tabId], requestMethods: ['post', 'put', 'delete', 'patch'],
        resourceTypes: ['main_frame', 'sub_frame', 'xmlhttprequest', 'other']}
    }];
    try { await dnr.updateSessionRules({removeRuleIds, addRules}); } catch { /* host permission may be missing */ }
  }
  task(ctx) {
    assert(ctx && typeof ctx.task_id === 'string' && ctx.task_id.length > 0);
    let t = this.tasks.get(ctx.task_id);
    if (!t) { t = {id: ctx.task_id, label: (ctx.task_label || 'Softmax task').slice(0, 64), group: null}; this.tasks.set(t.id, t); }
    return t;
  }
  async tab(id, task, ctx) {
    const owned = this.tabs.get(id);
    assert(owned?.task === task.id, 'permission_denied', 'tab is not part of this task');
    const tab = await this.api.tabs.get(id);
    allowedURL(tab.url, ctx);
    return tab;
  }
  async snapshot(id, ctx, options = {}) {
    const state = this.tabs.get(id);
    const seq = state.nav;
    const tab = await this.api.tabs.get(id); allowedURL(tab.url, ctx);
    const result = await this.dom(id, {op: 'snapshot', nav_seq: seq, ...options});
    assert(state.nav === seq, 'conflict', 'page navigated');
    return {tab_id: id, nav_seq: seq, url: cleanURL(tab.url), title: (tab.title || '').slice(0, 256), ...result};
  }
  async navigated(id, url) {
    const state = this.tabs.get(id); if (!state) return;
    state.nav++; this.nonces.clear();
    try { allowedURL(url, state.policy); }
    catch { await this.dom(id, {op: 'stop'}).catch(() => {}); return; }
    this.send({type: 'event', operation: 'browser.navigated', payload: {tab_id: id, nav_seq: state.nav, url: cleanURL(url)}});
  }
  async finish(task) {
    const actions = [];
    for (const [id, s] of this.tabs) {
      if (s.task !== task.id) continue;
      this.tabs.delete(id);
      if (s.owned && !s.keep) actions.push(this.api.tabs.remove(id));
      else if (!s.owned) {
        actions.push(s.previousGroup >= 0 ? this.api.tabs.group({tabIds: [id], groupId: s.previousGroup}) : this.api.tabs.ungroup([id]));
      }
      actions.push(this.fenceMutating(id, true));
    }
    this.tasks.delete(task.id); this.nonces.clear();
    await Promise.allSettled(actions); return {};
  }
  async dispatch(op, a, ctx, epoch) {
    const task = this.task(ctx);
    if (op === 'task.end') return this.finish(task);
    if (op === 'task.begin') {
      // Only the trusted native app can begin a NEW turn after Stop.
      for (const [id, state] of this.tabs) {
        if (state.task !== task.id) continue;
        await this.tab(id, task, ctx);
        await this.dom(id, {op: 'resume'});
      }
      this.stopped = false; return {};
    }
    this.live(epoch);
    if (op === 'browser.tabs') {
      const result = [];
      for (const [id, s] of this.tabs) {
        if (s.task !== task.id) continue;
        try {
          const t = await this.tab(id, task, ctx);
          result.push({tab_id: id, url: cleanURL(t.url), title: (t.title || '').slice(0, 256), active: !!t.active,
            ...(t.groupId >= 0 ? {group_id: t.groupId} : {}), owned: s.owned});
        } catch { /* background or denied tabs are not disclosed */ }
      }
      return {connected: true, browser: 'Chromium', tabs: result.slice(0, 128)};
    }
    if (op === 'browser.open') {
      allowedURL(a.url, ctx);
      let tab;
      if (a.tab_id !== undefined) {
        await this.tab(a.tab_id, task, ctx); this.live(epoch);
        tab = await this.api.tabs.update(a.tab_id, {url: a.url});
      } else {
        const [active] = await this.api.tabs.query({active: true, lastFocusedWindow: true});
        assert(active, 'unavailable', 'no active browser window'); this.live(epoch);
        tab = await this.api.tabs.create({url: a.url, active: false, windowId: active.windowId, index: active.index + 1});
        // Record ownership immediately, even if group creation or Stop races.
        this.tabs.set(tab.id, {task: task.id, owned: true, nav: 0, keep: false, policy: ctx});
        await this.fenceMutating(tab.id, false);
        try {
          this.live(epoch);
          task.group = await this.api.tabs.group({tabIds: [tab.id], ...(task.group !== null ? {groupId: task.group} : {})});
          await this.api.tabGroups.update(task.group, {title: task.label, color: 'blue', collapsed: false});
          this.live(epoch);
        } catch (e) { await this.api.tabs.remove(tab.id); this.tabs.delete(tab.id); throw e; }
      }
      await this.settle(tab.id, epoch);
      return this.snapshot(tab.id, ctx, {max_nodes: 128});
    }
    // Joining a user tab is HOST ONLY, never accepted as a browser.open shortcut.
    if (op === 'task.join_active') {
      const [tab] = await this.api.tabs.query({active: true, lastFocusedWindow: true});
      assert(tab && !this.tabs.has(tab.id), 'permission_denied'); allowedURL(tab.url, ctx);
      this.tabs.set(tab.id, {task: task.id, owned: false, nav: 0, previousGroup: tab.groupId, policy: ctx});
      await this.fenceMutating(tab.id, false);
      task.group = await this.api.tabs.group({tabIds: [tab.id], ...(task.group !== null ? {groupId: task.group} : {})});
      await this.api.tabGroups.update(task.group, {title: task.label, color: 'blue'}); return {};
    }
    const tab = await this.tab(a.tab_id, task, ctx); this.live(epoch);
    const state = this.tabs.get(tab.id);
    state.policy = ctx;
    if (op === 'browser.keep') {
      assert(state.owned, 'permission_denied'); assert(['result', 'waiting'].includes(a.why)); state.keep = a.why; return {};
    }
    if (op === 'browser.close') {
      assert(state.owned, 'permission_denied', 'never close a user tab');
      await this.api.tabs.remove(tab.id); this.tabs.delete(tab.id); return {};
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
    if (op === 'browser.batch') {
      assert(Array.isArray(a.steps) && a.steps.length >= 1 && a.steps.length <= 20);
      assert(a.nav_seq === state.nav, 'conflict', 'stale nav_seq');
      let completed = 0, stop = 'done';
      for (const step of a.steps) {
        this.live(epoch); if (a.nav_seq !== state.nav) { stop = 'navigated'; break; }
        try {
          await this.dom(tab.id, {op: 'step', step, nav_seq: a.nav_seq,
            sensitive_origin: ctx.sensitive_origins?.includes(originOf(tab.url)) || false});
          this.live(epoch); completed++;
        } catch (e) {
          if (e.code === 'cancelled') throw e;
          stop = e.code === 'dialog' ? 'dialog' : (e.code === 'conflict' ? 'navigated' : 'error');
          break;
        }
      }
      const snapshot = await this.snapshot(tab.id, ctx, {max_nodes: 128});
      return {tab_id: tab.id, nav_seq: state.nav, completed, stop, snapshot};
    }
    if (op === 'browser.prepare_commit') {
      assert(a.nav_seq === state.nav, 'conflict');
      const resolved = await this.dom(tab.id, {op: 'prepare', step: a.step, nav_seq: a.nav_seq});
      this.live(epoch);
      const nonce = crypto.randomUUID();
      this.nonces.set(nonce, {tab: tab.id, nav: state.nav, epoch, task: task.id, step: JSON.stringify(a.step), resolved, expires: Date.now() + 60000});
      return {origin: originOf(tab.url), target: resolved.target, action: a.step.kind, nonce, nav_seq: state.nav};
    }
    if (op === 'browser.commit') {
      const n = this.nonces.get(a.authorization_nonce); this.nonces.delete(a.authorization_nonce);
      assert(n && n.task === task.id && n.tab === tab.id && n.nav === state.nav && n.nav === a.nav_seq &&
        n.epoch === epoch && n.expires > Date.now() && n.step === JSON.stringify(a.step), 'permission_denied', 'native consent required');
      await this.fenceMutating(tab.id, true);
      try {
        await this.dom(tab.id, {op: 'commit', step: a.step, nav_seq: state.nav, resolved: n.resolved});
      } finally {
        await this.fenceMutating(tab.id, false);
      }
      this.live(epoch);
      const current = await this.api.tabs.get(tab.id); allowedURL(current.url, ctx);
      return {tab_id: tab.id, nav_seq: state.nav, url: cleanURL(current.url)};
    }
    if (op === 'browser.screenshot') {
      // captureVisibleTab is never allowed to accidentally capture another user tab.
      assert(tab.active, 'permission_denied', 'activate the task tab before screenshot');
      await this.dom(tab.id, {op: 'screenshot_check'}); this.live(epoch);
      const [active] = await this.api.tabs.query({active: true, windowId: tab.windowId});
      assert(active?.id === tab.id, 'conflict');
      const dataURL = await this.api.tabs.captureVisibleTab(tab.windowId, {format: 'png'}); this.live(epoch);
      const [after] = await this.api.tabs.query({active: true, windowId: tab.windowId});
      assert(after?.id === tab.id && tab.url === after.url, 'conflict');
      // The only raw-pixel route is private native messaging, never a guest result.
      return {__privateFrame: dataURL};
    }
    throw new BridgeError('unsupported', 'unknown browser operation');
  }
}

// Execute the actual Connect module with browser/runtime fixture adapters. No service calls.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { runInNewContext } from 'node:vm';
import { test } from 'node:test';

async function fixture({ realConversation = false } = {}) {
  const html = await readFile(new URL('../web/connect.html', import.meta.url), 'utf8');
  let source = html.match(/<script type="module">([\s\S]*?)<\/script>/)[1];
  source = source.replace(/^\s*import .*;$/gm, '').replace(/import\(/g, 'load(');
  const nodes = new Map();
  const element = () => ({ hidden: true, style: {}, classList: { toggle() {} }, children: [],
    append(...children) { this.children.push(...children); },
    replaceChildren(...children) { this.children = children; }, add() {},
    addEventListener() {}, setAttribute() {}, removeAttribute() {}, toggleAttribute() {},
    getBoundingClientRect: () => ({ height: 100 }) });
  const bear = element();
  const sessions = [], listeners = {};
  let watch, resolveAbout, hold = false, resolveProducer, producerCalls = 0, renders = 0;
  const conversationSource = (await readFile(new URL('../web/js/avatar-conversation.js', import.meta.url), 'utf8'))
    .replace(/^import .*;$/gm, '').replace('export function', 'function');
  let account = { state: 'account', cogent: 'fixture', avatar_conversation: true };
  const globals = {
    Option: class {},
    avatarOptions: () => ({ show() { renders++; }, clear() {} }),
    document: { createElement: element, getElementById: id => {
      if (!nodes.has(id)) nodes.set(id, element()); return nodes.get(id);
    }, querySelector: () => bear, body: element() },
    parent: {}, top: {}, window: {}, location: { hash: '', reload() {} },
    sessionStorage: { getItem: () => null, removeItem() {} },
    ResizeObserver: class { observe() {} }, URLSearchParams,
    setTimeout, clearTimeout, AbortController, console,
    crypto: { randomUUID: () => `conversation-${sessions.length}` },
    watchSoftmaxApp: cb => cb(false),
    addEventListener: (name, cb) => { listeners[name] = cb; },
    fetch: async (url, options) => {
      if (url.includes('/avatar-conversation/')) {
        producerCalls++;
        return new Promise(resolve => { resolveProducer = resolve; });
      }
      if (options.method !== 'GET') return { ok: true };
      if (hold) return new Promise(resolve => { resolveAbout = resolve; });
      return { ok: true, json: async () => account };
    },
    load: async path => {
      if (path.includes('avatar-conversation') && realConversation) return runInNewContext(
        `${conversationSource}; ({ avatarConversation })`, globals);
      if (path.includes('avatar-conversation')) return { avatarConversation() {
        const session = { closed: false, close() { this.closed = true; } };
        sessions.push(session); return session;
      } };
      if (path.includes('looks')) return { wear() {}, follow() {} };
      if (path.includes('coglet-runtime')) return {
        watch: cb => { watch = cb; }, joinFace() {}, watchFace() {},
      };
      return {};
    },
  };
  await runInNewContext(`(async () => { ${source} })()`, globals);
  const settle = () => new Promise(resolve => setImmediate(resolve));
  return { bear, nodes, sessions, listeners, settle,
    producerCalls: () => producerCalls, renders: () => renders,
    releaseProducer: () => resolveProducer({ ok: true, json: async () => ({ candidates: [], current: {} }) }),
    event: event => watch({ event }),
    account: value => { account = value; },
    hold: () => { hold = true; },
    release: async () => { hold = false; resolveAbout({ ok: true, json: async () => account }); await settle(); },
  };
}

test('termination immediately retires the real conversation and discards held producer replies', async () => {
  const f = await fixture({ realConversation: true });
  const old = f.bear.avatarSession;
  const pending = old.request('avatar_make', { brief: 'make main #123456' });
  assert.equal(f.producerCalls(), 1);
  assert.ok(f.nodes.get('avatar-options').children.length > 0);
  f.event('terminated'); // No disconnected or connected event follows yet.
  assert.equal(f.bear.avatarSession, undefined);
  assert.equal(old.scope(), undefined);
  assert.equal(f.nodes.get('avatar').hidden, true);
  assert.equal(f.nodes.get('avatar-options').children.length, 0);
  await old.request('avatar_make', { brief: 'retired form' });
  assert.equal(f.producerCalls(), 1, 'retired session cannot send another request');
  f.releaseProducer(); await pending;
  assert.equal(f.renders(), 0, 'held reply cannot reach the preview renderer before reconnect');
  assert.equal(f.nodes.get('avatar-options').children.length, 0);
  f.event('connected'); await f.settle();
  assert.ok(f.bear.avatarSession);
  assert.notEqual(f.bear.avatarSession, old);
  assert.equal(f.nodes.get('avatar').hidden, false);
});

test('reconnect revalidates capability and replaces the closed private session', async () => {
  const f = await fixture();
  assert.equal(f.sessions.length, 1);
  const old = f.bear.avatarSession;
  f.event('disconnected');
  assert.equal(old.closed, true);
  assert.equal(f.bear.avatarSession, undefined);
  assert.equal(f.nodes.get('avatar').hidden, true);
  f.event('connected'); await f.settle();
  assert.equal(f.sessions.length, 2);
  assert.notEqual(f.bear.avatarSession, old);
  assert.equal(f.nodes.get('avatar').hidden, false);
  f.event('disconnected');
  f.account({ state: 'account', cogent: 'fixture', avatar_conversation: false });
  f.event('connected'); await f.settle();
  assert.equal(f.bear.avatarSession, undefined);
  assert.equal(f.sessions.length, 2);
});

test('disconnect, termination or page teardown during revalidation cannot resurrect a session', async () => {
  for (const teardown of ['disconnected', 'terminated', 'pagehide']) {
    const f = await fixture();
    f.event('disconnected'); f.hold(); f.event('connected');
    await f.settle();
    if (teardown === 'pagehide') f.listeners.pagehide(); else f.event(teardown);
    await f.release();
    assert.equal(f.bear.avatarSession, undefined);
    assert.equal(f.sessions.length, 1);
    assert.equal(f.nodes.get('avatar').hidden, true);
  }
});

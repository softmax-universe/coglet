import {test} from 'node:test';
import assert from 'node:assert/strict';
import {parseHTML} from 'linkedom';
import {createFlightdeck} from '../index.mjs';

const setup = options => {
  const {document, window} = parseHTML('<main></main>');
  const prefs = new Map(), copied = [];
  const storage = {getItem: key => prefs.get(key) ?? null, setItem: (key, value) => prefs.set(key, value)};
  const root = document.querySelector('main');
  const deck = createFlightdeck(root, {storage, clipboard: {writeText: async text => copied.push(text)}, ...options});
  return {deck, root, document, window, prefs, storage, copied};
};
const click = (window, node) => node.dispatchEvent(new window.Event('click'));

test('FSF health, selection, compact inspector sparklines and unwrapped payload copy', async () => {
  const {deck, root, window, copied} = setup();
  const event = {id: 1, type: 'bus', data: {publisher: 'slow', event: {params: {instruction: 'Build a tower'}}}};
  deck.update({coglets: [{name: 'slow', health: 'healthy', internal: {inbox: [{ms: 20}], outbox: [{ms: 5}]}}, {name: 'factory', health: 'failed'}], edges: [{from: 'slow', to: 'factory'}], events: [event]});
  assert.equal(root.querySelectorAll('.fd-node[data-health=healthy]').length, 1);
  assert.equal(root.querySelectorAll('.fd-node[data-health=error]').length, 1);
  assert.equal(root.querySelectorAll('.fd-edge').length, 1);
  click(window, root.querySelector('.fd-node'));
  assert.equal(root.querySelectorAll('.fd-coglet-line .fd-spark').length, 2);
  assert.match(root.querySelector('.fd-events').textContent, /Build a tower/);
  assert.doesNotMatch(root.querySelector('.fd-events').textContent, /publisher|params/);
  click(window, root.querySelector('.fd-events .fd-copy')); await Promise.resolve();
  assert.deepEqual(JSON.parse(copied[0]), event);
  assert.equal(root.querySelector('button.fd-copy button.fd-copy'), null);
  assert.equal(root.querySelectorAll('button.fd-copy svg').length, root.querySelectorAll('button.fd-copy').length);
});
test('memory tabs, default collapsed skills, search and expansion survive updates', () => {
  const {deck, root, window} = setup();
  const snapshot = {memory: {timeline: [], world: [], skills: [{id: 'build', description: 'Build things'}], profile: {requests: [{id: 'r', text: 'Tower', outcomes: [{status: 'failed'}]}]}, updates: []}};
  deck.update(snapshot);
  assert.equal(root.querySelectorAll('[role=tab]').length, 5);
  click(window, [...root.querySelectorAll('[role=tab]')].find(node => node.textContent === 'Skills'));
  assert.equal(root.querySelector('.fd-skill').open, false);
  root.querySelector('.fd-skill').open = true;
  const input = root.querySelector('input'); click(window, root.querySelector('button[aria-label="Search memory"]'));
  input.value = 'build'; input.dispatchEvent(new window.Event('input'));
  deck.update(snapshot);
  assert.equal(root.querySelector('.fd-skill').open, true);
  assert.equal(input.value, 'build'); assert.equal(input.parentElement.hidden, false);
  assert.equal(root.querySelector('[role=tab][aria-selected=true]').textContent, 'Skills');
  input.value = 'absent'; input.dispatchEvent(new window.Event('input')); assert.equal(root.querySelector('.fd-skill').hidden, true);
  assert.match(root.textContent, /Requests & outcomes/); assert.match(root.textContent, /failed/);
});
test('panel persistence across updates/remount; prompt L1-L5 and Work/Factory failure split', () => {
  const {deck, root, window, storage} = setup();
  const toggle = root.querySelector('[data-panel=slow] .fd-disclosure'); click(window, toggle);
  deck.update({slow: {layers: [{id: 'L1', title: 'Policy', policy: {text: 'Be kind'}}]}, fast: {layers: [{id: 'L3', title: 'Request', text: 'Hi'}]}, work: [{id: 'goal', title: 'Tower', status: 'failed', phase: 'ended'}], factory: [{id: 'ticket', status: 'done'}]});
  assert.equal(toggle.getAttribute('aria-expanded'), 'false');
  assert.equal(root.querySelectorAll('[data-panel=slow] details').length, 5);
  assert.equal(root.querySelectorAll('[data-panel=fast] details').length, 5);
  assert.equal(root.querySelector('[data-panel=work] details').dataset.status, 'failed');
  assert.equal(root.querySelector('[data-panel=factory] details').dataset.status, 'done');
  deck.destroy(); const next = createFlightdeck(root, {storage});
  assert.equal(root.querySelector('[data-panel=slow] .fd-body').hidden, true); next.destroy();
});
test('100 full chat rows across ticks, replay deduplication, scope revocation and destroy', () => {
  const {deck, root} = setup();
  for (let id = 0; id < 105; id++) deck.update({scope: 'a', messages: [{id, role: 'user', text: `<img onerror=alert(1)> ${id}`}], latency: [{id, submit_to_ack_ms: 3, submit_to_first_reply_ms: id}]});
  assert.equal(root.querySelectorAll('.fd-message').length, 100); assert.equal(deck.history()[0].id, 5);
  assert.equal(root.querySelector('.fd-message img'), null);
  deck.update({messages: [{id: 104, text: 'full updated message'}]}); assert.equal(deck.history().length, 100);
  assert.match(root.querySelector('footer').textContent, /Ack 3ms \/ Reply 104ms \/ p50–p95 54ms–99ms/);
  deck.update({scope: 'b'}); assert.deepEqual(deck.history(), []); assert.equal(root.querySelectorAll('.fd-message').length, 0);
  assert.match(root.querySelector('footer').textContent, /Ack —/); assert.doesNotMatch(root.textContent, /full updated message/);
  deck.destroy(); assert.equal(root.children.length, 0); assert.throws(() => deck.update());
});
test('denied storage is optional; two instances stay isolated', () => {
  const badStorage = {getItem() { throw Error('denied'); }, setItem() { throw Error('quota'); }};
  const {deck, root, window} = setup({storage: badStorage});
  const second = createFlightdeck(root, {storage: badStorage});
  click(window, root.querySelector('.fd-disclosure')); deck.update(); second.update({messages: [{text: 'Only second'}]});
  assert.equal(deck.history().length, 0); assert.equal(second.history().length, 1);
  const ids = [...root.querySelectorAll('[id]')].map(node => node.id); assert.equal(new Set(ids).size, ids.length);
});

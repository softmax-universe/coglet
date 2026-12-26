import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { COLUMNS, NO_ROLE, Rates, Trends, bytes, chipText, clock, columnsFor, foldToFit, isHistory, linesOf, rowsOf, short, shownRows, summaryOf } from '../rows.mjs';

const coglet = (id, stats, more = {}) => ({ id, label: id, kind: 'coglet', status: 'running', stats, ...more });
const folder = (id, children, more = {}) => ({ id, label: id, kind: 'group', status: 'idle', children, ...more });
const view = (more = {}) => ({ sort: 'busy', down: true, tree: false, query: '', group: '', activeOnly: false, collapsed: new Set(), ...more });

/** The rows after the last of several polls; each is a list of children of the root. */
function polled(...polls) {
  const rates = new Rates();
  let model;
  for (const children of polls) {
    model = normalizeSnapshot({ scope: 's', root: folder('root', children) });
    for (const n of model.nodes.values()) rates.add(n.id, n.stats);
  }
  return { rows: rowsOf(model, rates), rates };
}
const ids = (rows, v) => shownRows(rows, v).map(r => r.id);

test('the filter finds a row by its dotted address and by part of one, in the tree and the list', () => {
  const { rows } = polled([folder('mac', [coglet('hub', undefined, { label: 'Coglet Hub', segment: 'CogletHub' }), coglet('other')],
    { label: 'On this Mac', segment: 'Mac' })]);
  const found = (query, tree) => ids(rows, view({ query, tree, sort: 'name', down: false }));
  for (const query of ['root.Mac.CogletHub', 'mac.cogleth', 'CogletHub']) {
    assert.deepEqual(found(query, false), ['hub'], query);
    assert.deepEqual(found(query, true), ['root', 'mac', 'hub'], query);
  }
  const [hub] = shownRows(rows, view({ query: 'root.Mac.CogletHub' }));
  assert.deepEqual([hub.name, hub.prefix], ['Coglet Hub', 'On this Mac/'], 'the row shows its labels');
});

test('rates come from the growth of the counters over the last minute', () => {
  const at = (s, steps, busySeconds) => [coglet('a', { at: s * 1000, steps, failed: 0, busySeconds, sent: 0 })];
  const { rows } = polled(at(0, 0, 0), at(30, 100, 1), at(60, 110, 4), at(90, 130, 7));
  const { own } = rows.get('a');
  assert.equal(own.rate, 30, '30 steps between the 30th and the 90th second');
  assert.equal(own.busy, 0.1);
  assert.equal(own.ms, 200);
  assert.equal(own.waiting, null, 'what nobody reported is not 0');
});

test('one sample gives totals and no rates, and a restart begins again', () => {
  const at = (t, steps) => [coglet('a', { at: t, steps, failed: 0, busySeconds: steps / 10 })];
  const first = polled(at(0, 50)).rows.get('a').own;
  assert.deepEqual([first.rate, first.busy, first.steps, first.ms], [null, null, 50, 100]);
  assert.equal(polled(at(0, 50), at(60_000, 3)).rows.get('a').own.rate, null);
  assert.equal(polled(at(0, 50), at(60_000, 3), at(120_000, 5)).rows.get('a').own.rate, 2);
  assert.equal(polled(at(5, 50), at(5, 60)).rows.get('a').own.rate, null, 'the same reading twice is one sample');
});

test('a program that began again has no rate until it was seen twice', () => {
  const at = (s, pid, busySeconds) => [coglet('app', { at: s * 1000, pid, busySeconds })];
  assert.equal(polled(at(0, 1, 500), at(30, 1, 510), at(40, 2, 1)).rows.get('app').own.busy, null);
  assert.equal(polled(at(0, 1, 5), at(30, 1, 6), at(40, 2, 7)).rows.get('app').own.busy, null, 'also when it used more already');
  assert.equal(polled(at(0, 1, 500), at(30, 2, 1), at(40, 2, 9)).rows.get('app').own.busy, 0.8);
});

test('a branch adds up what is in it, once', () => {
  const load = tokensPerMin => ({ load: { tokensPerMin } });
  const { rows } = polled([folder('device', [coglet('a', undefined, load(100)), coglet('b', undefined, load(100))], load(200))]);
  assert.equal(rows.get('device').sum.tokens, 200);
  assert.equal(rows.get('root').sum.tokens, 200);
  assert.equal(polled([folder('d', [coglet('a')], load(200))]).rows.get('root').sum.tokens, 200, 'what only the container knows counts');

  const runs = { load: { runsPerMin: 540 } };
  const mixed = s => [coglet('runner', undefined, runs), coglet('cloud', { at: s * 1000, steps: s * 10, failed: 0, busySeconds: s / 10 }), coglet('mac', { at: s * 1000, busySeconds: s })];
  assert.equal(Math.round(polled(mixed(0), mixed(60)).rows.get('root').sum.ms), 10, 'processor time is not divided by the steps of others');
});

test('a coglet is never more than all of the time busy, a program may use more than one processor', () => {
  const { rows } = polled(...[0, 60_000].map(at => [
    coglet('long', { at, steps: at ? 1 : 0, busySeconds: at ? 300 : 0 }), coglet('program', { at, busySeconds: at / 500, rssBytes: 1 })]));
  assert.equal(rows.get('long').own.busy, 1);
  assert.equal(rows.get('program').own.busy, 2);
});

/** What the page saw after readings of a node, at seconds of a time that is a whole number of hours. */
const HOUR = 1_800_000_000_000;
function seen(...readings) {
  const trends = new Trends();
  for (const [s, stats] of readings) trends.add('a', normalizeSnapshot({ scope: 's', root: coglet('a', { at: HOUR + s * 1000, ...stats }) }).nodes.get('a').stats);
  return (key, window = '5m') => trends.view(window).nodes.a?.[key] ?? null;
}

test('a sparkline spreads each growth over the time it took', () => {
  const of = seen([0, { steps: 5 }], [30, { steps: 25 }], [40, { steps: 35 }]);
  assert.deepEqual(of('steps').slice(-4), [0, 10, 10, 10]);
  assert.equal(of('steps').length, 20);
  assert.deepEqual(of('steps', '24h').slice(-2), [0, 30]);
  assert.equal(of('failed'), null, 'what nobody told takes no room');
});

test('a sparkline makes nothing up when a reading lacks a counter or a program began again', () => {
  assert.deepEqual(seen([0, {}], [15, { steps: 5000 }], [29, { steps: 5001 }])('steps').slice(-2), [0, 1]);
  assert.deepEqual(seen([0, { steps: 5000 }], [15, {}], [30, { steps: 5002 }])('steps').slice(-3), [1, 1, 0], 'it took the time between the two it is known for');
  assert.deepEqual(seen([0, { steps: 9 }], [14, { steps: 10 }], [20, { steps: 3 }], [29, { steps: 5 }])('steps').slice(-2), [1, 2]);
  assert.equal(seen([0, { pid: 1, busySeconds: 1 }], [14, { pid: 2, busySeconds: 9 }])('busySeconds'), null);
});

test('a sparkline counts no growth across a restart, also when the counter is first missing', () => {
  const of = seen([0, { pid: 1, steps: 10 }], [15, { pid: 2 }], [30, { pid: 2, steps: 5000 }]);
  for (const window of ['5m', '1h', '6h', '24h']) assert.equal(of('steps', window), null, window);
  assert.deepEqual(seen([0, { pid: 1, steps: 10 }], [15, { pid: 1 }], [30, { pid: 1, steps: 16 }])('steps').slice(-3), [3, 3, 0], 'the same program kept counting');
});

test('other numbers are the most they were, and old bars go', () => {
  const of = seen([0, { waiting: 2 }], [5, { waiting: 7 }], [10, { waiting: 0 }], [20, { waiting: 1 }]);
  assert.deepEqual(of('waiting').slice(-2), [7, 1]);
  assert.equal(seen([0, { waiting: 2 }], [400, { waiting: 0 }], [800, { steps: 1 }])('waiting'), null);
  assert.equal(seen([0, { waiting: 2 }], [400, { waiting: 0 }], [800, { steps: 1 }])('waiting', '1h').at(-5), 2);
});

test('after a gap in readings, rates use only the readings since', () => {
  const at = (s, steps) => [coglet('a', { at: s * 1000, steps, failed: 0, busySeconds: steps / 10 })];
  const before = [at(0, 0), at(10, 10)], after = 20 * 60;
  const first = polled(...before, at(after, 9000)).rows.get('a').own;
  assert.deepEqual([first.rate, first.busy, first.failRate, first.steps], [null, null, null, 9000], 'one reading since the gap');
  const { own } = polled(...before, at(after, 9000), at(after + 10, 9005)).rows.get('a');
  assert.equal(own.rate, 30);
  assert.equal(own.busy, 0.05);
  assert.equal(polled(at(0, 0), at(90, 30)).rows.get('a').own.rate, 20, 'as long as rates keep is no gap');
  assert.equal(polled(at(0, 0), at(90.001, 30)).rows.get('a').own.rate, null);
});

test('a sparkline has nothing in a gap, and keeps the bars from before it', () => {
  const reading = steps => ({ steps, waiting: 3, tokensPerMin: 50, rssBytes: 100 });
  for (const every of [2, 10]) {
    const after = 4 * 60; // the 17th of the 20 bars of 15 s
    const of = seen([0, reading(0)], [every, reading(4)], [after, reading(9000)], [after + every, reading(9006)]);
    const bars = (before, since) => [0, 0, 0, before, ...Array(15).fill(0), since];
    // The window ends with the bar of the last reading, so the first one is in its fourth bar.
    assert.deepEqual(of('steps'), bars(4, 6), `growth, every ${every} s`);
    for (const [key, n] of [['waiting', 3], ['tokensPerMin', 50], ['rssBytes', 100]]) assert.deepEqual(of(key), bars(n, n), `${key}, every ${every} s`);
  }
  assert.deepEqual(seen([0, { waiting: 1 }], [90, { waiting: 2 }])('waiting').slice(-7), Array(7).fill(2), 'no gap yet');
});

const column = key => COLUMNS.find(c => c.key === key);

test('failures without steps are no steps, in numbers and lines', () => {
  const at = (s, failed) => [folder('f', [
    coglet('a', { at: s * 1000, steps: s, failed: 0, busySeconds: s }), coglet('b', { at: s * 1000, failed })])];
  const { rows } = polled(at(0, 0), at(60, 30));
  const { own } = rows.get('b'), { sum } = rows.get('f');
  assert.deepEqual([own.rate, own.failRate, own.failed, own.ms], [null, 30, 30, null]);
  assert.deepEqual([sum.rate, sum.failRate, sum.ms], [60, 30, 1000], 'nor in what a folder adds up');
  assert.deepEqual(ids(rows, view({ activeOnly: true })).includes('b'), true, 'failing steps is activity');

  const step = 180_000, end = HOUR + step;
  const lines = linesOf({ step, count: 1, end, now: end, since: HOUR, nodes: { a: { steps: [6], busySeconds: [6] }, b: { failed: [30] } } }, rows);
  const of = (key, id, whole) => lines.of(column(key), rows.get(id), whole);
  assert.deepEqual([of('rate', 'b', false), of('failed', 'b', false)], [[0], [10]]);
  assert.deepEqual([of('rate', 'f', true), of('ms', 'f', true)], [[2], [1000]]);
});

test('a line has rates, adds up a branch, and is empty where nothing is known', () => {
  const steps = n => ({ steps: n, failed: 0, busySeconds: 1 });
  const { rows } = polled([folder('f', [coglet('a', steps(9)), coglet('b', steps(9))]), coglet('c', steps(9))]);
  const step = 180_000, end = HOUR + step;
  const history = {
    step, count: 4, end, now: end - step / 2, since: end - 2.5 * step,
    nodes: { a: { steps: [0, 3, 6, 3], failed: [0, 0, 0, 3], busySeconds: [0, 0, 18, 0] }, b: { steps: [0, 0, 6, 0] }, c: { steps: [0, 0, 3, 0] } },
  };
  const lines = linesOf(history, rows), of = (key, id, whole) => lines.of(column(key), rows.get(id), whole);
  assert.deepEqual(of('rate', 'a', false), [null, 2, 2, 4], 'the bars that are only partly known count for their part');
  assert.deepEqual(of('rate', 'f', true), [null, 2, 4, 4]);
  assert.deepEqual(of('rate', 'root', true), lines.total(column('rate')));
  assert.equal(lines.total(column('rate'))[2], 5);
  assert.deepEqual(of('busy', 'a', false)[2], 0.1);
  assert.deepEqual(of('ms', 'f', true)[2], 1500, 'the time of all by the steps of all');
  assert.deepEqual(of('waiting', 'c', false), [null, 0, 0, 0]);
});

test('a line counts as its number does', () => {
  const { rows } = polled([folder('f', [coglet('c', { steps: 1, busySeconds: 1, tokensPerMin: 5, tokensIn: 1 }), coglet('p', { busySeconds: 9 })])]);
  const minute = nodes => linesOf({ step: 60_000, count: 1, end: HOUR, now: HOUR, since: 0, nodes }, rows);
  const lines = minute({ c: { steps: [10], busySeconds: [1], tokensPerMin: [100], tokensIn: [100], unpriced: [2] }, p: { busySeconds: [60] } });
  assert.deepEqual(lines.of(column('ms'), rows.get('f'), true), [100], 'the time of a program is not divided by the steps of others');
  assert.deepEqual(lines.of(column('tokens'), rows.get('c'), false), [100], 'told twice, counted once');
  assert.deepEqual([lines.unpriced(rows.get('f'), true), lines.unpriced(rows.get('p'), false)], [true, false]);
  assert.equal(lines.unpriced(), true);
  const odd = minute({ c: { steps: [10], costUsd: null, unpriced: 3 }, p: { busySeconds: 'x' } });
  assert.deepEqual([odd.of(column('rate'), rows.get('f'), true), odd.unpriced()], [[10], false], 'what is no list is left out');
  const good = { step: 1, count: 1, end: 1, now: 1, since: 0, nodes: {} };
  assert.deepEqual([good, null, 'x', { error: 'x' }, { ...good, nodes: null }, { ...good, count: NaN }].map(isHistory), [true, false, false, false, false, false]);
});

test('a cost that lacks a price is never 0', () => {
  const at = (s, costUsd, unpriced) => [coglet('a', { at: s * 1000, costUsd, unpriced, tokensIn: s, tokensOut: s })];
  const shown = (...polls) => { const { own } = polled(...polls).rows.get('a'); return column('cost').show(own.cost, own); };
  assert.equal(shown(at(0, 0, 0), at(60, 0.25, 0)), '.250');
  assert.equal(shown(at(0, 0, 0), at(60, 0.25, 2)), '.250+');
  assert.equal(shown(at(0, 0, 0), at(60, 0, 2)), '?');
  assert.equal(shown(at(0, 1, 2), at(60, 1, 2)), '0', 'the last minute had no call');
  const { rows } = polled(at(0, 1, 2), at(60, 1, 2));
  assert.equal(rows.get('a').own.tokens, 120);
  assert.equal(column('spent').show(rows.get('a').own.spent, rows.get('a').own), '1.00+');
  const none = polled([coglet('a', { at: 1, steps: 1, cpuSeconds: 0, tokensIn: 0, tokensOut: 0, costUsd: 0, unpriced: 0 })]).rows;
  for (const key of ['cpu', 'tokens', 'cost', 'spent']) assert.ok(!columnsFor(none, 900).some(c => c.key === key), `${key} has nothing to say`);
});

const FLEET = [
  folder('team', [
    coglet('x', { at: 1, steps: 5, busySeconds: 9, waiting: 2 }, { note: 'Lints', status: 'faulted' }),
    coglet('y', { at: 1, steps: 5, busySeconds: 1, waiting: 0 }),
  ]),
  coglet('boss', { at: 1, steps: 1, busySeconds: 3 }, { cogletType: 'coglet', kind: 'group', children: [coglet('w', null, { status: 'paused' })] }),
  coglet('z', null),
];

test('the flat list has the coglets without the folders, and unknown values last either way', () => {
  const { rows } = polled(FLEET);
  assert.deepEqual(ids(rows, view({ sort: 'time' })), ['x', 'boss', 'y', 'w', 'z']);
  assert.deepEqual(ids(rows, view({ sort: 'time', down: false })), ['y', 'boss', 'x', 'w', 'z']);
  assert.deepEqual(ids(rows, view({ sort: 'name', down: false })), ['boss', 'w', 'x', 'y', 'z']);
  assert.equal(rows.get('x').prefix, 'team/');
  const broken = polled([folder('cloud', [coglet('a', null)], { status: 'attention', subtitle: 'Sign in' })]).rows;
  assert.deepEqual(ids(broken, view({ sort: 'name', down: false })), ['cloud', 'a'], 'a folder with something to say has a row');
});

test('a row says what a coglet is for, unless something else matters more', () => {
  const { rows } = polled([
    coglet('a', null, { role: ' Fixes tests ', subtitle: 'running' }),
    coglet('b', null, { role: 'Fixes lints', note: 'Failed: no tokens' }),
    coglet('c', null, { role: '', subtitle: 'running' }),
    coglet('d', null, { role: '', note: 'An old description' }),
    coglet('e', null, { subtitle: 'pid 7' }),
  ]);
  const said = id => [rows.get(id).note, rows.get(id).unstated];
  assert.deepEqual(['a', 'b', 'c', 'd', 'e'].map(said), [
    ['Fixes tests', false], ['Failed: no tokens', false], [NO_ROLE, true], ['An old description', false], ['pid 7', false]]);
  assert.deepEqual(ids(rows, view({ query: 'fixes', sort: 'name', down: false })), ['a', 'b'], 'found by its role also when it failed');
});

test('the filter finds a row by its subtitle also when its role fills the column', () => {
  const { rows } = polled([
    coglet('a', null, { role: 'Fixes tests', subtitle: 'not connected · 3 waiting' }),
    coglet('b', null, { role: 'Fixes lints', note: 'Failed: no tokens', subtitle: 'in front' }),
    coglet('c', null, { role: '', subtitle: 'in front' }),
    coglet('d', null, { role: 'Voice' }),
  ]);
  const found = (query, tree) => ids(rows, view({ query, tree, sort: 'name', down: false }));
  assert.deepEqual(found('not connected', false), ['a']);
  assert.deepEqual(found('3 Waiting', false), ['a']);
  assert.deepEqual(found('in front', false), ['b', 'c']);
  assert.deepEqual(found('in front', true), ['root', 'b', 'c']);
  assert.deepEqual(['a', 'b', 'c'].map(id => rows.get(id).note), ['Fixes tests', 'Failed: no tokens', NO_ROLE], 'the column says what it said');
});

test('the tree keeps children under their parent, and a folded row counts for what it hides', () => {
  const { rows } = polled(FLEET);
  const tree = more => ids(rows, view({ sort: 'time', tree: true, ...more }));
  assert.deepEqual(tree(), ['root', 'team', 'x', 'y', 'boss', 'w', 'z']);
  assert.deepEqual(tree({ collapsed: new Set(['team']) }), ['root', 'team', 'boss', 'w', 'z']);
  assert.deepEqual(tree({ query: 'lint', collapsed: new Set(['team']) }), ['root', 'team', 'x'], 'a match is shown with what it is in');
  assert.equal(rows.get('team').sum.time, 10);
  assert.equal(rows.get('team').below, 2);
});

test('a branch stands where all that is in it puts it, folded or not', () => {
  const { rows } = polled([
    coglet('boss', { at: 1, steps: 0, busySeconds: 0 }, { cogletType: 'coglet', children: [coglet('w', { at: 1, steps: 1, busySeconds: 9 })] }),
    coglet('z', { at: 1, steps: 1, busySeconds: 5 }),
  ]);
  const tree = more => ids(rows, view({ sort: 'time', tree: true, ...more }));
  assert.deepEqual(tree(), ['root', 'boss', 'w', 'z']);
  assert.deepEqual(tree({ collapsed: new Set(['boss']) }), ['root', 'boss', 'z']);
  const states = polled([folder('a', [coglet('ok', null)]), folder('b', [coglet('bad', null, { status: 'faulted' })])]).rows;
  assert.deepEqual(ids(states, view({ sort: 'word', down: false, tree: true, collapsed: new Set(['a', 'b']) })), ['root', 'b', 'a'], 'by the state that is shown');
});

test('by state the failures come first, then what to look at, and reversing reverses', () => {
  // Listed out of order. The time of each breaks the ties, the same way in both directions.
  const states = ['idle', 'healthy', 'stopped', 'error', 'odd', 'running', 'faulted', 'paused', 'attention', 'degraded'];
  const coglets = states.map((status, i) => coglet(status, { busySeconds: states.length - i }, { status }));
  const { rows } = polled(coglets);
  const sorted = (rows, more) => ids(rows, view({ sort: 'word', down: false, ...more }));
  const worstFirst = [['error', 'faulted', 'degraded'], ['attention'], ['odd'], ['paused'], ['healthy', 'running'], ['idle'], ['stopped']];
  assert.deepEqual(sorted(rows), worstFirst.flat());
  assert.deepEqual(sorted(rows, { down: true }), worstFirst.toReversed().flat());
  assert.deepEqual(sorted(rows).map(id => rows.get(id).word), ['ERROR', 'FAULT', 'FAULT', 'check', '?', 'paused', 'ok', 'run', 'idle', 'stop']);

  // In the tree a branch, here folded, stands where its branch state puts it.
  const folders = polled(states.map((status, i) => folder(`in ${status}`, [coglet(status, { busySeconds: states.length - i }, { status })]))).rows;
  const collapsed = new Set(states.map(status => `in ${status}`));
  // A folder has no time of its own, so those that are alike go by name, in both directions.
  const byName = worstFirst.map(alike => alike.toSorted());
  const inTree = order => ['root', ...order.flat().map(status => `in ${status}`)];
  assert.deepEqual(sorted(folders, { tree: true, collapsed }), inTree(byName));
  assert.deepEqual(sorted(folders, { tree: true, collapsed, down: true }), inTree(byName.toReversed()));
  // Unfolded, what is in a branch stays below it.
  assert.deepEqual(sorted(folders, { tree: true }), ['root', ...byName.flat().flatMap(status => [`in ${status}`, status])]);
});

test('a branch says that something in it fails, and a folder what runs in it', () => {
  const kid = (id, status) => coglet(id, { steps: 1 }, { status });
  const word = (folderStatus, ...kids) => polled([folder('f', kids.map((s, i) => kid(`k${i}`, s)), { status: folderStatus })]).rows.get('f').branch.word;
  assert.equal(word('idle', 'running', 'paused'), 'run');
  assert.equal(word('idle', 'paused', 'stopped'), 'paused');
  assert.equal(word('idle', 'running', 'faulted'), 'FAULT');
  assert.equal(word('attention', 'running'), 'check', 'a folder with something to say says that');
  assert.equal(word('attention', 'faulted'), 'FAULT');
  const boss = status => polled([coglet('b', { steps: 1 }, { cogletType: 'coglet', status: 'paused', children: [kid('w', status)] })]).rows;
  assert.equal(boss('running').get('b').branch.word, 'paused', 'a coglet has a state of its own');
  assert.equal(boss('faulted').get('root').branch.word, 'FAULT');
});

test('a tree opens level by level as far as it fits, and later only new branches are folded', () => {
  const lanes = (n, size) => Array.from({ length: n }, (_, l) => folder(`l${l}`, Array.from({ length: size }, (_, i) => coglet(`${l}.${i}`, null))));
  const collapsed = new Set(), known = new Set(), fold = (children, most) => foldToFit(polled(children).rows, collapsed, known, most);
  fold(lanes(3, 5), 19);
  assert.deepEqual([...collapsed], [], 'root, three lanes and 15 coglets fit');
  collapsed.clear(); known.clear();
  fold(lanes(3, 5), 18);
  assert.deepEqual([...collapsed], ['l0', 'l1', 'l2'], 'a level opens as a whole or not at all');
  collapsed.delete('l1'); // somebody opens it
  fold(lanes(4, 5), 10);
  assert.deepEqual([...collapsed].sort(), ['l0', 'l2', 'l3']);
  fold(lanes(4, 5), 100);
  assert.deepEqual([...collapsed].sort(), ['l0', 'l2', 'l3'], 'what is folded stays so');
  collapsed.clear(); known.clear();
  fold([folder('team', lanes(3, 5))], 4);
  assert.deepEqual([...collapsed].sort(), ['l0', 'l1', 'l2'], 'the way to the first choice is open');
  collapsed.clear(); known.clear();
  fold([folder('x', lanes(1, 60)[0].children)], 40);
  assert.deepEqual([...collapsed], [], 'also when a lot is there');
  collapsed.clear(); known.clear();
  fold([folder('big', lanes(1, 60)[0].children), folder('small', [coglet('s', null)])], 40);
  assert.deepEqual([...collapsed], ['big'], 'a large branch does not keep the small ones folded');
  collapsed.clear(); known.clear();
  fold([folder('mid', lanes(1, 18)[0].children), ...lanes(4, 6).slice(1)], 40);
  assert.deepEqual([...collapsed], ['mid'], 'nor does one of medium size');
});

test('filters by words, state and activity', () => {
  const { rows } = polled(FLEET);
  assert.deepEqual(ids(rows, view({ query: 'TEAM lint' })), ['x']);
  assert.deepEqual(ids(rows, view({ group: 'paused' })), ['w']);
  assert.deepEqual(ids(rows, view({ activeOnly: true })), ['x', 'z'], 'what reports no numbers and runs is not called idle');
});

test("'Active only' keeps the rows to check, and leaves out paused, idle and stopped ones", () => {
  const quiet = (id, status) => coglet(id, null, { status });
  const { rows } = polled([
    folder('cloud', [quiet('a', 'idle')], { status: 'attention', subtitle: 'Sign in' }),
    quiet('host', 'attention'), quiet('held', 'paused'), quiet('off', 'stopped'), quiet('sleepy', 'idle'),
  ]);
  const active = tree => ids(rows, view({ activeOnly: true, tree, sort: 'name', down: false }));
  assert.deepEqual(active(false), ['cloud', 'host']);
  assert.deepEqual(active(true), ['root', 'cloud', 'host'], 'in the tree with what they are in');
});

test('rows that are held stay in place, and new ones come after them', () => {
  const { rows } = polled(FLEET);
  assert.deepEqual(ids(rows, view({ sort: 'time', held: new Map([['y', 0], ['x', 1], ['z', 2]]) })), ['y', 'x', 'z', 'boss', 'w']);
});

test('the summary counts coglets by state and adds up their numbers', () => {
  const { count, groups, sum } = summaryOf(polled(FLEET).rows);
  assert.equal(count, 5);
  assert.deepEqual(groups, { running: 3, failing: 1, paused: 1, idle: 0, stopped: 0, unknown: 0 });
  assert.equal(sum.waiting, 2);
  assert.equal(sum.tokens, null);
});

test('a chip names rows to check and paused rows, and counts what a click on it shows', () => {
  const chip = (...statuses) => {
    const { rows } = polled([folder('f', statuses.map((status, i) => coglet(`k${i}`, null, { status })), { status: 'attention' })]);
    return [chipText(rows, 'paused'), ids(rows, view({ group: 'paused' })).length, summaryOf(rows).groups.paused];
  };
  assert.deepEqual(chip('attention', 'running'), ['1 check', 1, 1], 'the folder to check is no coglet');
  assert.deepEqual(chip('paused', 'paused'), ['2 paused', 2, 2]);
  assert.deepEqual(chip('paused', 'attention', 'paused'), ['1 check, 2 paused', 3, 3]);
  assert.deepEqual(chip('running'), ['0 paused', 0, 0], 'a chosen chip stays when its rows are gone');
  assert.equal(chipText(polled(FLEET).rows, 'running'), '3 running');
});

test('what is outside is listed and not counted as a coglet', () => {
  const outside = (id, more) => ({ id, label: id, kind: 'external', status: 'running', ...more });
  const model = normalizeSnapshot({
    scope: 's', root: folder('root', [coglet('a')]), externals: [outside('adapter'), outside('remote', { stats: { steps: 1 } })],
  });
  const rows = rowsOf(model, new Rates());
  assert.deepEqual([summaryOf(rows).count, summaryOf(rows).groups.running], [2, 2]);
  assert.deepEqual(ids(rows, view({ group: 'running' })).sort(), ['a', 'remote'], 'a count shows what it counted');
  assert.deepEqual(ids(rows, view()).sort(), ['a', 'adapter', 'remote']);
});

test('columns without data are left out, and the least important ones go first when it is narrow', () => {
  const keys = (rows, space) => columnsFor(rows, space).map(c => c.key);
  const { rows } = polled(FLEET);
  const wide = keys(rows, 400);
  assert.ok(wide.includes('busy'), 'it is known from the first sample on that there will be a rate');
  for (const none of ['tokens', 'rss', 'sent', 'pid', 'owner', 'code']) assert.ok(!wide.includes(none), none);
  assert.deepEqual(keys(rows, 45), ['word', 'name', 'busy']);
  assert.deepEqual(keys(rows, 1), ['word', 'name']);
  const owners = (...names) => polled([names.map((owner, i) => coglet(`o${i}`, { owner }))].flat()).rows;
  assert.ok(!keys(owners('me', 'me'), 400).includes('owner'), 'one owner for all says nothing');
  assert.ok(keys(owners('me', 'you'), 400).includes('owner'));
});

test('a sparkline gives way to a column, unless the person chose it', () => {
  const { rows } = polled(FLEET);
  const modes = (space, chosen) => Object.fromEntries(columnsFor(rows, space, chosen).map(c => [c.key, c.mode]));
  assert.equal(modes(400).busy, 'both');
  assert.equal(modes(400).time, 'number');
  const narrower = Array.from({ length: 200 }, (_, i) => modes(200 - i));
  assert.ok(narrower.some(m => m.busy === 'both' && m.waiting === 'number'), 'the most important line goes last');
  assert.ok(narrower.every(m => m.busy !== 'both' || m.note), 'after the lines, the role still has its place');
  const chosen = modes(70, { rate: 'both', busy: 'line' });
  assert.deepEqual([chosen.busy, chosen.rate], ['line', 'both']);
  for (const space of [1, 45, 70, 100, 150, 400]) {
    const used = columnsFor(rows, space).reduce((sum, c) => sum + c.wide + 1, 0);
    assert.ok(used <= space || space === 1, String(space));
  }
});

test('numbers are short, and nothing that happened is shown as 0', () => {
  assert.deepEqual([null, 0, 0.01, 1, 2.46, 9.97, 999.6, 12_345, 999_700].map(short),
    ['—', '0', '<0.1', '1', '2.5', '10', '1.0k', '12k', '1.0M']);
  assert.deepEqual([null, 0, 61.057, 3_600, 90_061, 400_000].map(clock), ['—', '0:00.00', '1:01.05', '1:00:00', '25:01:01', '111h']);
  assert.deepEqual([null, 2048, 212 * 1024 ** 2, 1.5 * 1024 ** 3].map(bytes), ['—', '2.0K', '212M', '1.5G']);
});

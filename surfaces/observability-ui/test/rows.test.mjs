import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { NO_ROLE, Rates, bytes, clock, columnsFor, foldToFit, rowsOf, short, shownRows, summaryOf } from '../rows.mjs';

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

test('the trend spreads each growth over the time it took', () => {
  const rates = new Rates();
  const stats = (at, steps) => ({ at, steps, failed: 0, sent: 0, busySeconds: null });
  assert.equal(rates.trend('a'), null);
  rates.add('a', stats(270_000, 0)); rates.add('a', stats(300_000, 20));
  assert.deepEqual(rates.trend('a').slice(-3), [null, 10, 10]);
  assert.equal(rates.trend('a').length, 20);
});

/** Rates after readings 15 s apart, as a host that leaves counters out gives them. */
function partly(...steps) {
  const rates = new Rates();
  steps.forEach((n, i) => rates.add('a', { at: 1_000_000 + i * 15_000, pid: 1, steps: n, failed: null, sent: null, busySeconds: null }));
  return rates;
}
const known = rates => rates.trend('a').filter(v => v !== null);

test('a counter that was missing is a gap in the trend, not growth from 0', () => {
  assert.deepEqual(partly(null, 5000, 5001).trend('a').slice(-3), [null, null, 1]);
  const between = partly(5000, null, 5001);
  assert.deepEqual(known(between), [], 'neither side of the missing reading is made up');
  assert.equal(between.perMinute('a', 'steps'), 2, 'and it is no restart, so the history stays');
  assert.deepEqual(known(partly(5000, null, 5001, 5003)), [2]);
});

test('a counter that shrank is a restart, also across a missing reading', () => {
  for (const rates of [partly(5000, 5001, 3), partly(5000, 5001, null, 3)]) {
    assert.equal(rates.trend('a'), null);
    assert.equal(rates.perMinute('a', 'steps'), null);
  }
  assert.deepEqual(known(partly(5000, null, 3, 4)), [1]);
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

test('numbers are short, and nothing that happened is shown as 0', () => {
  assert.deepEqual([null, 0, 0.01, 1, 2.46, 9.97, 999.6, 12_345, 999_700].map(short),
    ['—', '0', '<0.1', '1', '2.5', '10', '1.0k', '12k', '1.0M']);
  assert.deepEqual([null, 0, 61.057, 3_600, 90_061, 400_000].map(clock), ['—', '0:00.00', '1:01.05', '1:00:00', '25:01:01', '111h']);
  assert.deepEqual([null, 2048, 212 * 1024 ** 2, 1.5 * 1024 ** 3].map(bytes), ['—', '2.0K', '212M', '1.5G']);
});

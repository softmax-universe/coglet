import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { performance } from "node:perf_hooks";
import { bears, schemes, behaviors, sequences } from "../web/js/babybear/catalog.js";
import { CompactPlayer } from "../web/js/babybear/compact.js";
import { Player } from "../web/js/babybear/pose.js";
import { appearance, selection, load, save } from "../web/js/babybear/selection.js";
const legacy = JSON.parse(readFileSync(new URL("../../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json", import.meta.url)));
const source = JSON.parse(readFileSync(new URL("../../../apps/softmax-mac/BearKit/Assets/behaviors.json", import.meta.url)));

test("all ten IDs, eight palettes and 97 behaviors match the source registry", () => {
  assert.deepEqual(bears.map(b => b.id), [1,2,3,4,5,6,7,8,9,10]);
  assert.equal(schemes.length, 8);
  assert.equal(source.behaviors.length, 97);
  assert.deepEqual(Object.keys(behaviors).filter(n => !n.startsWith("_")).sort(), source.behaviors.map(b => b.name).sort());
  for (const bear of bears) for (const scheme of schemes) {
    const value = { bear: bear.id, scheme: scheme.name };
    let stored;
    const storage = { setItem: (_, v) => { stored = v; }, getItem: () => stored };
    assert.deepEqual(save(storage, value), value);
    assert.deepEqual(load(storage), value);
    assert.equal(appearance(value).id, bear.id);
    assert.equal(appearance(value).colors.main, scheme.colors?.main ?? bear.palette.main);
  }
  assert.equal(appearance(selection()).legacy, true);
  assert.deepEqual(load({ getItem() { throw Error(); } }), selection());
  assert.deepEqual(load({ getItem: () => '{' }), selection());
  assert.deepEqual(selection({ bear: 99, scheme: 'bad' }), selection());
  assert.deepEqual(save(undefined, { bear: 7, scheme: 'mint' }), { bear: 7, scheme: 'mint' });
});

test("every behavior renders finite compact poses on every bear, including reduced motion", () => {
  for (const bear of bears) for (const behavior of source.behaviors) {
    const player = new CompactPlayer(legacy);
    player.select(bear.id); player.show(behavior.name, 0);
    for (const clock of [0, .5, 3, 12, 39, 80]) for (const still of [false, true]) {
      const pose = player.pose(clock, still);
      for (const [key, value] of Object.entries(pose)) if (typeof value === 'number') {
        assert.ok(Number.isFinite(value), `${bear.name}/${behavior.name}/${key}`);
      }
    }
  }
});

test("playback instance follows the rendered layer and repeated beats, not every draw", () => {
  const p = new CompactPlayer(legacy);
  p.show('poke', 0); p.pose(0);
  const first = p.instance;
  p.pose(.8); assert.equal(p.instance, first);
  p.show('poke', .9); p.pose(.9);
  assert.notEqual(p.instance, first);
  const second = p.instance;
  p.pose(1.7); assert.equal(p.instance, second);
  p.pose(1.8, false, 'listening'); const voice = p.instance;
  p.show('poke', 1.9); p.pose(1.9, false, 'listening');
  assert.equal(p.instance, voice, 'covered beats do not restart attention');
  p.pose(2); assert.notEqual(p.instance, voice);
  p.show('working', 3.1); p.pose(3.1); const work = p.instance;
  p.show('working', 3.2); p.pose(3.2); assert.equal(p.instance, work);
});

test("long waits change ideas but only explicit work signals reach working poses", () => {
  assert.ok(sequences['long-wait'].every(([name]) => !['working','long-work'].includes(name)));
  const player = new CompactPlayer(legacy);
  player.show('thinking', 0);
  const poses = [11,19,27,31,35,39,43].map(t => player.pose(t));
  assert.ok(new Set(poses.map(p => `${p.rot}/${p.gx}/${p.hy}`)).size > 3);
  assert.ok(poses.every(p => p.name === 'thinking'));
  player.show('working', 50);
  assert.equal(player.pose(51).name, 'working');
  player.show('idle', 52);
  assert.equal(player.pose(53).name, 'idle');
  player.show('not-a-behavior', 54);
  assert.equal(player.pose(55).name, 'idle');
});

test("listening and speech override beats and waits; switching preserves state", () => {
  const player = new CompactPlayer(legacy);
  player.show('poke', 0);
  assert.equal(player.pose(.1, false, 'speaking').name, 'speaking');
  assert.equal(player.showing, 'speaking');
  assert.equal(player.pose(.2, false, 'listening').name, 'listening');
  player.show('thinking', 1);
  for (const bear of bears) {
    player.select(bear.id);
    assert.equal(player.pose(15, false, 'speaking').name, 'speaking');
    assert.equal(player.pose(16).name, 'thinking');
  }
  const a = player.pose(20, true), b = player.pose(21, true);
  assert.deepEqual(a, b, 'reduce motion remains still within a sequence step');
});

test("gestures preserve thinking signatures and the original long-wait clock", () => {
  for (const bear of bears) for (const gesture of ['poke', 'bop', 'clap']) {
    const player = new CompactPlayer(legacy), reference = new CompactPlayer(legacy);
    for (const p of [player, reference]) { p.select(bear.id); p.show('thinking', 0); }
    player.show(gesture, 20);
    assert.equal(player.pose(20.1).name, gesture, 'gesture overlays a long wait');
    assert.equal(player.pose(20.2, false, 'speaking').name, 'speaking');
    assert.equal(player.pose(20.3, false, 'listening').name, 'listening');
    for (const clock of [24, 29, 36, 43]) {
      assert.deepEqual(player.pose(clock), reference.pose(clock),
        `${bear.name}/${gesture}: resume the original long-wait phase`);
    }
    player.show('idle', 44);
    assert.equal(player.pose(45).name, 'idle');
  }
  // A gesture before the long-wait threshold must also restore the selected signature.
  for (const bear of bears.slice(1)) {
    const player = new CompactPlayer(legacy), reference = new CompactPlayer(legacy);
    for (const p of [player, reference]) { p.select(bear.id); p.show('thinking', 0); }
    player.show('poke', 2);
    assert.equal(player.pose(2.1).name, 'poke');
    assert.deepEqual(player.pose(4), reference.pose(4));
    assert.deepEqual(player.pose(11), reference.pose(11));
  }
});

test("legacy persistent expressions keep their classification and poses", () => {
  const names = Object.keys(legacy).filter(name => !name.startsWith('_') &&
    !Object.hasOwn(legacy._beats, name) && !legacy._v2_beats.includes(name));
  assert.ok(names.includes('quiet') && names.includes('surprised'));
  for (const name of names) {
    const player = new CompactPlayer(legacy), reference = new Player(legacy);
    for (const p of [player, reference]) { p.show('happy', 0); p.show(name, 1); }
    for (const clock of [1.1, 4, 9, 14]) {
      const actual = player.pose(clock, true), expected = reference.pose(clock, true);
      assert.equal(actual.name, expected.name, `${name} remains persistent at ${clock}`);
      // Thinking/work intentionally gain signatures and sequences, not other legacy states.
      if (!['thinking', 'working'].includes(name)) assert.deepEqual(actual, expected, name);
    }
  }
});

test("legacy beats retain explicit and v2 expression-duration expiry", () => {
  const names = [...new Set([...Object.keys(legacy._beats), ...legacy._v2_beats])];
  assert.ok(names.includes('blep'));
  for (const name of names) {
    const player = new CompactPlayer(legacy), reference = new Player(legacy);
    const expression = { ...legacy[name], ...legacy[name].v2 };
    const end = 1 + (legacy._beats[name] ?? (expression.dur || 1));
    for (const p of [player, reference]) { p.show('happy', 0); p.show(name, 1); }
    for (const clock of [1.1, end - .001, end, end + .3, end + 4]) {
      assert.deepEqual(player.pose(clock), reference.pose(clock), `${name} at ${clock}`);
      assert.equal(player.showing, reference.showing);
    }
    assert.equal(player.showing, 'happy', `${name} returns to the persistent state`);
  }
});

test("catalog-only beats still expire back to the persistent state", () => {
  const names = Object.keys(behaviors._beats).filter(name => !Object.hasOwn(legacy, name));
  assert.ok(names.includes('clap'));
  for (const name of names) {
    const player = new CompactPlayer(legacy);
    player.show('happy', 0); player.show(name, 1);
    assert.equal(player.pose(1.1).name, name);
    assert.equal(player.pose(1 + behaviors._beats[name]).name, 'happy');
  }
});

test("bounded pose CPU and payload budget (no meshes or gallery)", () => {
  const file = readFileSync(new URL('../web/js/babybear/catalog.js', import.meta.url));
  assert.ok(file.length < 100_000, `${file.length} bytes`);
  const player = new CompactPlayer(legacy); player.show('thinking', 0);
  const start = performance.now();
  for (let i = 0; i < 2400; i++) player.pose(i / 24);
  const elapsed = performance.now() - start;
  console.log(`2400 poses: ${elapsed.toFixed(1)}ms; catalog: ${file.length} bytes`);
  assert.ok(elapsed < 2000, `100 animation seconds consumed ${elapsed}ms CPU-bound wall time`);
});

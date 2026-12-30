// The browser's reader, player and rig against BearKit: swift.json is the output of the
// Swift player and rig (bears-swift/make.sh).
//   node --test dev/bears-3d.test.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync, readdirSync } from "node:fs";
import { readBear, readProps } from "../web/js/babybear/bear-file.js";
import { BearPlayer, behaviors } from "../web/js/babybear/bear-player.js";
import { pose } from "../web/js/babybear/bear-rig.js";
import { palette } from "../web/js/babybear/bear-palette.js";

const assets = new URL("../../../apps/softmax-mac/BearKit/Assets/", import.meta.url);
const file = name => new Uint8Array(readFileSync(new URL(name, assets)));
const json = name => JSON.parse(readFileSync(new URL(name, assets), "utf8"));
const lib = behaviors(json("behaviors.json"));
const models = readdirSync(assets).filter(n => /^\d\d-.*\.bear$/.test(n)).sort();

test("every bear and the props are read, and damaged files are refused", async () => {
  assert.equal(models.length, 10);
  for (const [i, name] of models.entries()) {
    const model = await readBear(file(name));
    assert.equal(model.h.num, i + 1);
    assert.equal(model.vertices.length, model.h.verts * 36);
    assert.equal(model.texture.length, model.h.tex ** 2 * 4);
    for (const scheme of json("schemes.json").schemes) {
      const p = palette(model.h, scheme);
      assert.equal(p.colors.length, model.h.roles.length);
      assert.ok(p.colors.flat().every(Number.isFinite));
    }
  }
  const props = await readProps(file("props.bear"));
  assert.equal(props.vertices.length, props.h.verts * 36);
  const good = file("07-bramble.bear"), magic = good.slice(), payload = good.slice();
  magic[0] = 0; payload.fill(0, 16);
  for (const bad of [new Uint8Array(), good.slice(0, 16), good.slice(0, -1), magic, payload]) {
    await assert.rejects(readBear(bad));
    await assert.rejects(readProps(bad));
  }
});

const close = (got, want, within, what) => {
  assert.equal(got.length, want.length, what);
  got.forEach((v, i) => assert.ok(Math.abs(v - want[i]) <= within, `${what}[${i}]: ${v}, Swift ${want[i]}`));
};
test("player and rig give what the Swift code gives", async () => {
  const cases = JSON.parse(readFileSync(new URL("bears-swift/swift.json", import.meta.url), "utf8"));
  assert.ok(cases.length >= 7);
  for (const c of cases) {
    const { h } = await readBear(file(models[c.bear - 1]));
    const player = new BearPlayer(lib, h);
    player.level = c.level ?? null; player.gaze = c.gaze ?? null;
    if (c.play) player.play(c.name); else player.setBase(c.name);
    for (let i = 0; i < Math.trunc(c.seconds * 240); i++) player.step();
    const P = pose(h, lib, player), what = `bear ${c.bear} ${c.name}`;
    close(player.out, c.values, 1e-4, `${what} channels`);
    P.nodes.forEach((m, i) => close(m, c.nodes[i], 1e-3, `${what} node ${i}`));
    P.arms.forEach((a, i) => {
      close(a.elbow, c.arms[i].elbow, 1e-3, `${what} elbow`);
      for (const bone of ["upper", "lower"]) { // q and -q are one rotation
        const sign = Math.sign(a[bone].reduce((n, v, k) => n + v * c.arms[i][bone][k], 0));
        close(a[bone].map(v => v * sign), c.arms[i][bone], 1e-3, `${what} ${bone}`);
      }
    });
    close(P.morph, c.morph, 1e-4, `${what} morphs`);
    P.balls.forEach((b, i) => close(b, c.balls[i], 1e-3, `${what} ball`));
    assert.deepEqual(P.props.map(p => p.mesh), c.props.map(p => p.mesh), what);
    P.props.forEach((p, i) => close(p.m, c.props[i].m, 1e-3, `${what} prop ${p.mesh}`));
  }
});

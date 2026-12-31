import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync, readdirSync } from "node:fs";
import { readBear, readProps } from "../web/js/babybear/bear-file.js";
import { extend, wear, outfits, COLORS } from "../web/js/babybear/wear.js";
import { ID, mm } from "../web/js/babybear/bear-rig.js";
import { selection, load, save } from "../web/js/babybear/selection.js";
import { selectionOf, apply } from "../web/js/babybear/looks.js";

const assets = new URL("../../../apps/softmax-mac/BearKit/Assets/", import.meta.url);
const bytes = name => new Uint8Array(readFileSync(new URL(name, assets)));

test("real props retain every base byte and mesh; accessories begin after base index count", async () => {
  const base = await readProps(bytes("props.bear")), before = structuredClone(base);
  // Exercise both accepted types, including a byte view into a larger buffer.
  const padded = new Uint8Array(base.indices.length + 16); padded.set(base.indices, 8);
  for (const indices of [base.indices, padded.subarray(8,-8), new Uint32Array(base.indices.buffer)]) {
    const props = extend({ ...base, indices }), baseI = new Uint32Array(base.indices.buffer);
    assert.deepEqual(props.vertices.subarray(0,base.vertices.length),base.vertices);
    assert.deepEqual(props.indices.subarray(0,baseI.length),baseI);
    assert.deepEqual(props.h.palette.slice(0,base.h.palette.length),base.h.palette);
    assert.deepEqual(props.h.palette.slice(base.h.palette.length),COLORS);
    for (const [name,range] of Object.entries(base.h.meshes)) assert.deepEqual(props.h.meshes[name],range);
    let offset = baseI.length;
    for (const [name,[start,count]] of Object.entries(props.h.meshes).filter(([n]) => n.startsWith("w_"))) {
      assert.equal(start,offset,name); assert.ok(count > 0 && count % 3 === 0,name);
      for (const i of props.indices.subarray(start,start+count)) assert.ok(i >= base.h.verts && i < props.h.verts);
      offset += count;
    }
    assert.equal(offset,props.indices.length);
    assert.equal(props.vertices.length,props.h.verts*36);
    assert.equal(extend(props),props,"idempotent shared loading");
    const d = new DataView(props.vertices.buffer);
    for (let i = base.h.verts*36; i < props.vertices.length; i += 36) {
      for (const j of [0,4,8]) assert.ok(Number.isFinite(d.getFloat32(i+j,true)));
      assert.ok(d.getUint8(i+24) < props.h.palette.length);
    }
  }
  assert.deepEqual(base,before,"input is not mutated");
});

test("all accessories fit each bear's dimensions and follow the appropriate posed bone", async () => {
  const props = extend(await readProps(bytes("props.bear")));
  const moved = [...ID]; moved[12] = .4; moved[14] = .2;
  for (const name of readdirSync(assets).filter(n => /^\d\d-.*\.bear$/.test(n))) {
    const {h} = await readBear(bytes(name));
    for (const [outfit] of outfits) {
      const nodes = Array.from({length:37},() => ID), rest = wear(outfit)(h,{nodes});
      assert.equal(rest.length,1); assert.ok(props.h.meshes[rest[0].mesh]);
      assert.ok(rest[0].m.every(Number.isFinite));
      const bone = outfit === "raincoat" || outfit === "emerald-scarf" ? 1 : 2;
      nodes[bone] = moved;
      assert.deepEqual(wear(outfit)(h,{nodes})[0].m,mm(moved,rest[0].m),`${name}/${outfit}`);
    }
  }
  for (const unknown of [null,"none","future-outfit"]) assert.deepEqual(wear(unknown)({},{}),[]);
});

test("API selection and partial local saves retain unknown outfits until explicitly removed", () => {
  let stored = JSON.stringify({bear:2,scheme:"mint",outfit:"future-outfit"});
  const storage = {getItem: () => stored, setItem: (_,v) => {stored=v;}};
  assert.equal(save(storage,{scheme:"panda"}).outfit,"future-outfit");
  assert.equal(load(storage).outfit,"future-outfit");
  assert.equal(selection({outfit:"future-outfit"}).outfit,"future-outfit");
  assert.equal(save(storage,{outfit:null}).outfit,null);
  for (const outfit of [null,"future-outfit",...outfits.map(([n]) => n)]) {
    const face = {}; apply(face,{avatar:"mochi",colors:"mint",outfit});
    assert.deepEqual(face.appearance,{bear:2,scheme:"mint",outfit});
    assert.deepEqual(selectionOf({avatar:"mochi",colors:"mint",outfit}),face.appearance);
  }
});

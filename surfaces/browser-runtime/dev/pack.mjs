// Build a launch message from a guest: {manifest, files, catalog, grants, ...}.
// Development only. The provenance record is well formed but unsigned; a real
// launch must carry the router's signed package.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");

/** Deterministic CBOR for a flat map of short ASCII strings. */
function cborTextMap(map) {
  const text = (s) => Buffer.concat([
    s.length < 24 ? Buffer.of(0x60 | s.length) : Buffer.of(0x78, s.length), Buffer.from(s)]);
  const entries = Object.entries(map).map(([k, v]) => [text(k), text(v)]);
  entries.sort(([a], [b]) => Buffer.compare(a, b));
  return Buffer.concat([Buffer.of(0xa0 | entries.length), ...entries.flat()]);
}

export function pack({ wasm, manifest, catalog, seed = 7 }) {
  const code = readFileSync(wasm);
  const local = (what) => sha(`coglet browser dev ${what}`);
  const provenance = cborTextMap({
    version: "2.0", source_tree: local("source"), recipe_sha256: local("recipe"),
    policy_sha256: local("policy"), transform_sha256: local("transform"),
    original_sha256: local("original"), rewritten_sha256: sha(code),
  });
  const parsed = JSON.parse(readFileSync(manifest));
  return {
    manifest: parsed,
    files: {
      "/code/bin/step.wasm": code.toString("hex"),
      "/code/build/provenance.cbor": provenance.toString("hex"),
    },
    catalog: readFileSync(catalog, "utf8"),
    grants: parsed.required_capabilities,
    trace_id: "0".repeat(32),
    seed,
  };
}

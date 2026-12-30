// Wraps BearKit's assets, their only copy in git, as JavaScript modules for build.sh:
// the web files that Cogora serves are pages, scripts and Wasm only.
//   node dev/bear-models.mjs [OUT]
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { pathToFileURL } from "node:url";

const assets = new URL("../../../apps/softmax-mac/BearKit/Assets/", import.meta.url);
const out = process.argv[2] ? pathToFileURL(`${process.argv[2]}/`) : new URL("../build/web/js/babybear/models/", import.meta.url);
const read = name => readFileSync(new URL(name, assets));
const base64 = name => JSON.stringify(read(name).toString("base64"));
mkdirSync(out, { recursive: true });
function write(name, text) {
  writeFileSync(new URL(name, out), text);
  console.log(`${name}: ${text.length} bytes, ${gzipSync(text).length} with gzip`);
}
for (const name of readdirSync(assets).filter(n => /^\d\d-.*\.bear$/.test(n)).sort()) {
  write(name.replace(".bear", ".js"), `export default ${base64(name)};\n`);
}
write("library.js", `export default {"behaviors":${read("behaviors.json")},"schemes":${read("schemes.json")},"props":${base64("props.bear")}};\n`);

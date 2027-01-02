// dev/eval-bundle.sh on a made-up checkout: `node --test dev/eval-bundle.test.mjs`.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("eval-bundle.sh", import.meta.url));

test("the same commit gives the same bundle, with its hashes", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "eval-bundle-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const source = join(dir, "source"), runtime = join(source, "surfaces/browser-runtime");
  const write = (path, text) => {
    mkdirSync(dirname(join(runtime, path)), { recursive: true });
    writeFileSync(join(runtime, path), text);
  };
  const git = (...args) => execFileSync("git", ["-C", source, "-c", "user.name=t", "-c", "user.email=t@t",
    "-c", "commit.gpgsign=false", ...args], { encoding: "utf8" }).trim();
  const pack = (out) => execFileSync("bash", [script, source, join(dir, out)], { stdio: "pipe" });
  write("dev/character.mjs", "// unchanged\n");
  git("init", "-q");
  git("add", ".");
  git("commit", "-qm", "made up");
  write("build/web/core.wasm", "built");
  write("untracked", "left out");

  pack("one");
  write("build/web/core.wasm", "built"); // A newer time, the same bytes.
  pack("two");
  const name = `coglet-browser-eval-${git("rev-parse", "HEAD")}`;
  const archive = (out) => readFileSync(join(dir, out, `${name}.tar.gz`));
  assert.ok(archive("one").equals(archive("two")));
  execFileSync("sha256sum", ["--check", "--quiet", `${name}.tar.gz.sha256`], { cwd: join(dir, "one") });

  execFileSync("tar", ["-xzf", join(dir, "one", `${name}.tar.gz`), "-C", dir]);
  const unpacked = join(dir, name);
  execFileSync("sha256sum", ["--check", "--strict", "--quiet", "SHA256SUMS"], { cwd: unpacked });
  assert.deepEqual(readdirSync(unpacked).sort(), ["SHA256SUMS", "build", "dev", "manifest.json", "smoke.sh"]);
  assert.equal(readFileSync(join(unpacked, "dev/character.mjs"), "utf8"), "// unchanged\n");
  assert.equal(JSON.parse(readFileSync(join(unpacked, "manifest.json"))).source.commit, git("rev-parse", "HEAD"));

  write("dev/character.mjs", "// changed\n");
  assert.throws(() => pack("three"), /tracked files differ/);
});

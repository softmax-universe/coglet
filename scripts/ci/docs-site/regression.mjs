// Verify that the smoke gate rejects representative broken sites, not just today's site.
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, cp, symlink, readFile, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
const repo = fileURLToPath(new URL('../../../', import.meta.url));
const root = await mkdtemp(path.join(tmpdir(), 'docs-smoke-'));
const runner = path.join(root, 'scripts/ci/docs-site');
try {
  await mkdir(runner, { recursive: true });
  await cp(path.join(repo, 'docs'), path.join(root, 'docs'), { recursive: true });
  await cp(new URL('smoke.mjs', import.meta.url), path.join(runner, 'smoke.mjs'));
  await symlink(fileURLToPath(new URL('node_modules', import.meta.url)), path.join(runner, 'node_modules'));
  for (const entry of await (await import('node:fs/promises')).readdir(repo)) {
    if (!['docs', 'scripts', '.git'].includes(entry)) {
      await symlink(path.join(repo, entry), path.join(root, entry));
    }
  }
  const cases = [
    ['docs/index.html', s => s.replace('</a>', '</a><a href="slides/">slides</a>'), /Broken target/],
    ['docs/index.html', s => s.replace('url=site/', 'url=missing/'), /Expected site\/ redirect/],
    ['docs/site/assets/specs.js', s => s + '\nconst = invalid;', /SyntaxError/],
    ['docs/site/assets/specs.js', s => s + '\nthrow new Error("render regression");', /render regression/],
    ['docs/site/assets/style.css', s => s + '\nbody { background-image: url(missing.png); }', /Broken target|missing.png/],
    ['docs/site/index.html', s => s.replace('assets/art/hero.jpg', 'assets/art/missing.jpg'), /Broken target/],
  ];
  for (const [relative, mutate, expected] of cases) {
    const file = path.join(root, relative);
    const original = await readFile(file, 'utf8');
    try {
      await writeFile(file, mutate(original));
      const result = spawnSync(process.execPath, [path.join(runner, 'smoke.mjs')], {
        encoding: 'utf8', timeout: 45000, env: { ...process.env, DOCS_SITE_URL: '' },
      });
      assert.notEqual(result.status, 0, `${relative} mutation must fail`);
      assert.match(result.stdout + result.stderr, expected, `${relative} must fail for the intended reason`);
      console.log(`Rejected regression: ${relative} (${expected})`);
    } finally { await writeFile(file, original); }
  }
} finally { await rm(root, { recursive: true, force: true }); }

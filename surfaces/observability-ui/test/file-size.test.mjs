import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

// The required `docs` check (scripts/ci/check_file_loc.py) fails a source file over this; this needs no git.
const MAX_LINES = 1000;
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** Newlines, plus one for an unterminated last line: as check_file_loc.py counts. */
const lineCount = text => text.split('\n').length - (text === '' || text.endsWith('\n') ? 1 : 0);

test(`no UI source file has more than ${MAX_LINES} lines`, () => {
  const files = fs.readdirSync(ROOT).filter(name => /\.(mjs|js|css|html)$/.test(name));
  assert.ok(files.includes('canvas.mjs'), 'expected to read the folder of the UI files');
  const long = files.map(name => [name, lineCount(fs.readFileSync(path.join(ROOT, name), 'utf8'))])
    .filter(([, lines]) => lines > MAX_LINES)
    .map(([name, lines]) => `${name} has ${lines} lines, more than ${MAX_LINES}: move a cohesive part into its own module`);
  assert.deepEqual(long, [], long.join('\n'));
});

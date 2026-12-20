import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const css = fs.readFileSync(path.join(ROOT, 'styles.css'), 'utf8');

test('interactive controls have a visible :focus-visible ring', () => {
  assert.match(css, /\.obs-root :focus-visible\s*\{[^}]*outline:\s*2px solid/);
  assert.match(css, /\.obs-root \.obs-tree-row:focus-visible/);
  assert.match(css, /\.node-box:focus-visible > rect\.frame/);
});

test('no rule removes focus outline without a :focus-visible replacement', () => {
  // Pre-existing inputs used `outline: none`; each must be re-ringed under :focus-visible.
  assert.match(css, /\.log-filter-input:focus-visible/);
  assert.match(css, /input:focus-visible/);
});

test('prefers-reduced-motion disables animations and transitions', () => {
  const m = css.match(/@media \(prefers-reduced-motion: reduce\)\s*\{([\s\S]*?)\n\}/);
  assert.ok(m, 'reduced-motion media block present');
  assert.match(m[1], /animation:\s*none !important/);
  assert.match(m[1], /transition:\s*none !important/);
  assert.match(m[1], /\.wire-flow\.flow-on\s*\{\s*display:\s*none/);
});

test('camera fit animation honours reduced motion', () => {
  const js = fs.readFileSync(path.join(ROOT, 'canvas.mjs'), 'utf8');
  assert.match(js, /prefers-reduced-motion: reduce/);
});

test('tree.mjs implements arrow-key navigation with tree roles', () => {
  const js = fs.readFileSync(path.join(ROOT, 'tree.mjs'), 'utf8');
  for (const k of ['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End']) assert.ok(js.includes(`'${k}'`), k);
  for (const r of ["'tree'", "'treeitem'", "'group'", 'aria-expanded']) assert.ok(js.includes(r), r);
});

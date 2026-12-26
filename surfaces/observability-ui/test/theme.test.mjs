import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const RUNTIME_FILES = [
  'index.mjs',
  'model.mjs',
  'camera-input.mjs',
  'canvas.mjs',
  'cardtext.mjs',
  'descriptors.mjs',
  'panel.mjs',
  'resize.mjs',
  'routing.mjs',
  'rows.mjs',
  'table.mjs',
  'styles.css',
];
const REQUIRED_TOKENS = [
  '--plate-root',
  '--plate-group',
  '--plate-ext',
  '--plate-cog',
  '--plate-sub',
  '--card-stroke',
  '--card-stroke-attn',
  '--card-stroke-err',
  '--bar-track',
  '--wire-label-bg',
  '--wire-label-data',
  '--wire-label-policy',
  '--wire-label-patches',
  '--wire-label-exceptions',
  '--minimap-node',
  '--minimap-node-sel',
  '--minimap-stroke',
  '--topbar-bg',
  '--surface-1',
  '--surface-2',
  '--surface-3',
  '--ink',
  '--ink-soft',
  '--muted',
  '--dim',
];

function parseBlockTokens(block) {
  const out = new Map();
  for (const m of block.matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/gi)) {
    out.set(m[1], m[2].trim());
  }
  return out;
}

function luminance(hex) {
  const raw = hex.replace('#', '');
  const vals = [0, 2, 4].map(i => parseInt(raw.slice(i, i + 2), 16) / 255);
  const lin = vals.map(v => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
}

function contrastRatio(a, b) {
  const [lo, hi] = [luminance(a), luminance(b)].sort((x, y) => x - y);
  return (hi + 0.05) / (lo + 0.05);
}

test('runtime assets preserve ConsoleWindow security and 120fps CSS invariants', () => {
  for (const file of RUNTIME_FILES) {
    const full = path.join(ROOT, file);
    assert.ok(fs.existsSync(full), `missing runtime asset ${file}`);
    const text = fs.readFileSync(full, 'utf8');
    assert.ok(!/\.innerHTML\s*=/.test(text), `${file} must not assign innerHTML`);
    assert.ok(!text.includes('https://'), `${file} must not contain external https:// URLs`);
    assert.ok(!/backdrop-filter\s*:/.test(text), `${file} must not use backdrop-filter`);
    assert.ok(!/drop-shadow\s*\(/.test(text), `${file} must not use SVG drop-shadow`);
  }
});

test('canvas.mjs, panel.mjs, and styles.css define and consume dark/light theme tokens with >= 4.5:1 contrast', () => {
  const css = fs.readFileSync(path.join(ROOT, 'styles.css'), 'utf8');
  const canvas = fs.readFileSync(path.join(ROOT, 'canvas.mjs'), 'utf8');
  const panel = fs.readFileSync(path.join(ROOT, 'panel.mjs'), 'utf8');

  assert.ok(css.includes('@media (prefers-color-scheme: light)'));
  assert.ok(css.includes('.obs-root:not([data-theme="dark"])'));
  assert.ok(css.includes('.obs-root[data-theme="light"], [data-theme="light"] .obs-root'));
  assert.ok(css.includes('.obs-root[data-theme="dark"], [data-theme="dark"] .obs-root'));

  // Split CSS into token blocks vs component rules and ensure zero hardcoded hex/rgba in component rules.
  const rulesStart = css.indexOf('.obs-root *,');
  assert.ok(rulesStart > 0, 'expected component rules marker');
  const componentRules = css.slice(rulesStart);
  assert.equal(
    componentRules.match(/#[0-9a-fA-F]{3,8}|rgba?\(/g),
    null,
    'component rules in styles.css must use semantic CSS custom properties only',
  );

  // Extract the dark block (also the default) and the explicit light block.
  const darkMatch = css.match(/\.obs-root\[data-theme="dark"\],\s*\[data-theme="dark"\]\s*\.obs-root\s*\{([\s\S]*?)\n\}/);
  const lightMatch = css.match(/\.obs-root\[data-theme="light"\],\s*\[data-theme="light"\]\s*\.obs-root\s*\{([\s\S]*?)\n\}/);
  assert.ok(darkMatch && lightMatch, 'expected dark and light token blocks');
  const darkTokens = parseBlockTokens(darkMatch[1]);
  const lightTokens = parseBlockTokens(lightMatch[1]);

  for (const tok of REQUIRED_TOKENS) {
    assert.ok(darkTokens.has(tok), `missing dark token ${tok}`);
    assert.ok(lightTokens.has(tok), `missing light token ${tok}`);
  }

  // Verify canvas.mjs and panel.mjs consume semantic tokens rather than hardcoded dark hex plates.
  for (const tok of ['--plate-root', '--plate-group', '--plate-ext', '--plate-cog', '--plate-sub', '--card-stroke', '--bar-track', '--wire-label-bg', '--minimap-node']) {
    assert.ok(canvas.includes(`var(${tok})`), `canvas.mjs must reference var(${tok})`);
  }
  assert.ok(panel.includes("stroke: 'var(--dim)'"), 'panel.mjs crosshair must reference var(--dim)');

  // Verify WCAG AA >= 4.5:1 contrast across SVG card plates & UI surfaces in both themes.
  const bgKeys = ['--bg', '--topbar-bg', '--surface-1', '--surface-2', '--surface-3', '--plate-root', '--plate-ext', '--plate-cog', '--plate-sub'];
  const fgKeys = ['--ink', '--ink-soft', '--muted'];
  const wireLabelFgs = ['--wire-label-data', '--wire-label-policy', '--wire-label-patches', '--wire-label-exceptions'];
  for (const [themeName, map] of [['dark', darkTokens], ['light', lightTokens]]) {
    for (const fg of fgKeys) {
      for (const bg of bgKeys) {
        const ratio = contrastRatio(map.get(fg), map.get(bg));
        assert.ok(
          ratio >= 4.5,
          `${themeName} ${fg} (${map.get(fg)}) on ${bg} (${map.get(bg)}) contrast ${ratio.toFixed(2)} < 4.5`,
        );
      }
    }
    for (const wfg of wireLabelFgs) {
      const ratio = contrastRatio(map.get(wfg), map.get('--wire-label-bg'));
      assert.ok(
        ratio >= 4.5,
        `${themeName} ${wfg} (${map.get(wfg)}) on --wire-label-bg (${map.get('--wire-label-bg')}) contrast ${ratio.toFixed(2)} < 4.5`,
      );
    }
  }
});

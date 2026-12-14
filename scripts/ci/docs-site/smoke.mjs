// Run: npm ci --prefix scripts/ci/docs-site && npm test --prefix scripts/ci/docs-site
// Install Chromium first: npx --prefix scripts/ci/docs-site playwright install chromium
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile, readdir, stat } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { chromium } from 'playwright';

const repo = fileURLToPath(new URL('../../../', import.meta.url));
const docs = path.join(repo, 'docs');
const prefix = '/coglet/'; // Catch paths that work at / but break on project Pages.
async function walk(dir) {
  const files = await readdir(dir, { withFileTypes: true });
  return (await Promise.all(files.map(e => e.isDirectory()
    ? walk(path.join(dir, e.name)) : path.join(dir, e.name)))).flat();
}
const files = [path.join(docs, 'index.html'), ...await walk(path.join(docs, 'site'))];
for (const file of files.filter(f => f.endsWith('.js'))) {
  execFileSync(process.execPath, ['--check', file], { stdio: 'inherit' });
}
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css',
  '.jpg': 'image/jpeg', '.png': 'image/png', '.svg': 'image/svg+xml' };
const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, 'http://localhost');
    assert(url.pathname.startsWith(prefix), `Outside Pages root: ${url.pathname}`);
    let file = path.resolve(docs, decodeURIComponent(url.pathname.slice(prefix.length)));
    assert(file.startsWith(docs + path.sep) || file === docs);
    if ((await stat(file)).isDirectory()) file = path.join(file, 'index.html');
    const body = await readFile(file);
    res.writeHead(200, { 'Content-Type': types[path.extname(file)] || 'application/octet-stream' });
    res.end(body);
  } catch {
    res.writeHead(404); res.end('Not found');
  }
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = `http://127.0.0.1:${server.address().port}`;
const base = process.env.DOCS_SITE_URL || origin + prefix;
const errors = [];
let browser;
let checked = 0;
const seen = new Set();
async function checkTarget(raw, source) {
  const url = new URL(raw, source);
  if (url.origin !== new URL(base).origin || !['http:', 'https:'].includes(url.protocol)) return;
  assert(url.pathname.startsWith(new URL(base).pathname), `Outside Pages root: ${url}`);
  const key = url.href;
  if (seen.has(key)) return;
  seen.add(key);
  const response = await fetch(url);
  assert.equal(response.status, 200, `Broken target ${url} (from ${source})`);
  if (url.hash && /text\/html/.test(response.headers.get('content-type') || '')) {
    const page = await browser.newPage({ javaScriptEnabled: false });
    try {
      await page.setContent(await response.text());
      assert(await page.evaluate(id => !!document.getElementById(id) ||
        [...document.getElementsByName(id)].length > 0, decodeURIComponent(url.hash.slice(1))),
      `Missing fragment ${url}`);
    } finally { await page.close(); }
  }
  checked++;
}
try {
  browser = await chromium.launch();
  const context = await browser.newContext();
  // External typography isn't a local asset; avoid network-dependent font failures.
  await context.route('https://fonts.googleapis.com/**', route => route.fulfill({ contentType: 'text/css', body: '' }));
  await context.route('https://fonts.gstatic.com/**', route => route.fulfill({ body: '' }));
  const page = await context.newPage();
  page.on('pageerror', e => errors.push(String(e)));
  page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
  page.on('requestfailed', req => errors.push(`Request failed: ${req.url()} ${req.failure()?.errorText}`));
  page.on('response', res => { if (res.status() >= 400) errors.push(`${res.status()} ${res.url()}`); });
  for (const file of files.filter(f => f.endsWith('.html'))) {
    const url = new URL(path.relative(docs, file).split(path.sep).join('/'), base).href;
    // Parse inert HTML first so the redirect cannot hide stale fallback links.
    const html = await readFile(file, 'utf8');
    const inert = await browser.newPage({ javaScriptEnabled: false });
    await inert.route('**/*', route => route.abort());
    await inert.setContent(html.replace(/<meta\b[^>]*http-equiv=["']refresh["'][^>]*>/gi, ''));
    const links = await inert.locator('[href], [src]').evaluateAll(nodes => nodes.flatMap(n =>
      ['href', 'src'].filter(a => n.hasAttribute(a)).map(a => n.getAttribute(a))));
    await inert.close();
    for (const link of links) await checkTarget(link, url);
    if (file === path.join(docs, 'index.html')) {
      assert.match(html, /http-equiv="refresh" content="0; url=site\/"/i, 'Expected site/ redirect');
    }
    await page.goto(url, { waitUntil: 'networkidle' });
    await page.waitForURL(new URL('site/', base).href.replace(/\/$/, '/**'));
    assert(await page.locator('main').isVisible(), 'Main content must render');
    const figures = page.locator('figure[data-diagram]');
    assert(await figures.count() > 0, 'Expected architecture diagrams');
    assert.equal(await figures.locator('svg').count(), await figures.count(), 'Every diagram must mount');
    assert.equal(await page.locator('a[data-spec]:not([data-decorated])').count(), 0, 'All spec keys must resolve');
    const rendered = await page.locator('[href], [src]').evaluateAll(nodes => nodes.flatMap(n =>
      ['href', 'src'].filter(a => n.hasAttribute(a)).map(a => n.getAttribute(a))));
    for (const link of rendered) await checkTarget(link, page.url());
    assert(await page.locator('img').evaluateAll(imgs => imgs.every(i => i.complete && i.naturalWidth > 0)), 'Images decode');
    // Exercise keyboard code and ensure the retired shortcut cannot navigate to slides.
    await page.keyboard.press('s');
    assert(new URL(page.url()).pathname.startsWith(new URL('site/', base).pathname));
    await page.keyboard.press('?');
    await page.keyboard.press('Escape');
    const specs = await page.evaluate(() => Object.values(window.COGLET.SPECS));
    for (const spec of specs.filter(s => !s.ref && s.status !== 'planned')) {
      await stat(path.join(repo, spec.path)); // GitHub main links must exist in this checkout.
    }
    const repoPaths = await page.locator('[data-repo]').evaluateAll(nodes => nodes.map(n => n.dataset.repo));
    for (const p of repoPaths) await stat(path.join(repo, p));
  }
  for (const file of files.filter(f => f.endsWith('.css'))) {
    const css = await readFile(file, 'utf8');
    const source = new URL(path.relative(docs, file), base).href;
    for (const match of css.matchAll(/url\(\s*["']?([^\s"')]+)["']?\s*\)|@import\s+["']([^"']+)["']/g)) {
      const target = match[1] || match[2];
      if (!target.startsWith('#')) await checkTarget(target, source);
    }
  }
  assert.deepEqual(errors, [], 'Browser must render without console errors, failed requests or HTTP errors');
  console.log(`Docs smoke passed: ${checked} local targets, JS syntax, redirect, images, specs and diagrams; zero browser errors (${base}).`);
} finally {
  await browser?.close();
  await new Promise(resolve => server.close(resolve));
}

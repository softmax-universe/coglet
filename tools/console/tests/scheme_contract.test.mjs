// Run from the repo root: node --test tools/console/tests/*.test.mjs
//
// Pins the sandbox contract of the Softmax.app Console scheme handler: the `csp` string and the
// `indexHTML` multi-line literal in apps/softmax-mac/Sources/SoftmaxApp/ConsoleWindow.swift.
// The Console loads operator / inspection bridges, so the CSP is a security boundary, yet no
// other test looks at it (test_bundle_allowlist.py pins the asset-name set, host_bridge.test.mjs
// pins host.mjs behaviour, test_server_get.py / test_console.py pin the Python server's CSP).
//
// The literals are extracted at test time (no copy to drift). If their shape changes, extraction
// fails loudly instead of silently testing something else. Test-only: no production file is
// changed and the CSP is neither tightened nor loosened here; current behaviour is pinned.
import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

const SWIFT = fileURLToPath(new URL('../../../apps/softmax-mac/Sources/SoftmaxApp/ConsoleWindow.swift', import.meta.url));
const SWIFT_SRC = readFileSync(SWIFT, 'utf8');

// ---- extraction (copied pattern from host_bridge.test.mjs) ------------------

function dedentLiteral(name, body) {
  const lines = body.split('\n');
  for (const line of lines) {
    assert.ok(line === '' || line.startsWith('    '), `${name} line is not indented by 4 spaces: ${JSON.stringify(line)}`);
  }
  const text = lines.map(l => l.slice(4)).join('\n');
  assert.ok(text.trim().length > 0, `extracted ${name} is empty`);
  return text;
}

function extractCSP(src) {
  const m = /static let csp = "([^"\n]*)"/.exec(src);
  assert.ok(m, 'ConsoleWindow.swift: could not find the single-line `csp = "..."` literal (shape changed?)');
  assert.ok(!m[1].includes('\\'), 'csp literal contains a backslash/escape/interpolation; extraction is no longer faithful');
  return m[1];
}

function extractIndexHTML(src, csp) {
  const m = /indexHTML = """\n([\s\S]*?)\n    """/.exec(src);
  assert.ok(m, 'ConsoleWindow.swift: could not find the `indexHTML = """` multi-line literal (shape changed?)');
  // Substitute the one interpolation exactly as Swift would, then insist nothing else is left.
  const html = dedentLiteral('indexHTML', m[1]).split('\\(csp)').join(csp);
  assert.ok(!html.includes('\\('), 'indexHTML contains a Swift interpolation other than \\(csp); extraction is no longer faithful');
  return html;
}

function extractHostMJS(src) {
  const m = /hostMJS = """\n([\s\S]*?)\n    """/.exec(src);
  assert.ok(m, 'ConsoleWindow.swift: could not find the `hostMJS = """` multi-line literal (shape changed?)');
  const js = dedentLiteral('hostMJS', m[1]);
  assert.ok(!js.includes('\\('), 'hostMJS contains a Swift interpolation; extraction is no longer faithful');
  return js;
}

function extractAllowedAssets(src) {
  // Same regex shape as test_bundle_allowlist.py (not imported).
  const dict = /allowedAssets\s*:\s*\[\s*String\s*:\s*String\s*\]\s*=\s*\[([\s\S]*?)\n\s*\]/.exec(src);
  assert.ok(dict, 'allowedAssets dictionary literal not found in ConsoleWindow.swift');
  const names = new Set();
  for (const e of dict[1].matchAll(/"([^"]+)"\s*:\s*"([^"]+)"/g)) names.add(e[1]);
  assert.ok(names.size > 0, 'allowedAssets is empty');
  return names;
}

// ---- checkers (pure; each returns a list of problems) ------------------------

function parseCSP(csp) {
  const map = {};
  const problems = [];
  for (const raw of csp.split(';')) {
    const part = raw.trim();
    if (!part) continue;
    const [name, ...sources] = part.split(/\s+/);
    if (name in map) problems.push(`duplicate CSP directive ${name}`);
    map[name] = sources;
  }
  return {map, problems};
}

const EXPECTED_CSP = {
  'default-src': ["'none'"],
  'script-src': ["'self'"],
  'style-src': ["'self'", "'unsafe-inline'"],
  'img-src': ["'none'"],
  'connect-src': ["'none'"],
  'frame-ancestors': ["'none'"],
  'base-uri': ["'none'"],
};

function checkCSPExact(csp) {
  const {map, problems} = parseCSP(csp);
  const want = Object.keys(EXPECTED_CSP);
  for (const d of want) if (!(d in map)) problems.push(`CSP directive ${d} is missing`);
  for (const d of Object.keys(map)) if (!(d in EXPECTED_CSP)) problems.push(`unexpected CSP directive ${d} ${map[d].join(' ')}`);
  for (const d of want) {
    if (d in map && JSON.stringify(map[d]) !== JSON.stringify(EXPECTED_CSP[d])) {
      problems.push(`CSP ${d} is ${JSON.stringify(map[d])}, expected ${JSON.stringify(EXPECTED_CSP[d])}`);
    }
  }
  return problems;
}

function checkCSPInvariants(csp) {
  const {map, problems} = parseCSP(csp);
  const script = map['script-src'] ?? [];
  if (!('script-src' in map)) problems.push('script-src is missing');
  for (const s of script) {
    if (s === "'self'") continue;
    if (s === "'unsafe-inline'") problems.push("script-src must not allow 'unsafe-inline'");
    else if (s === "'unsafe-eval'") problems.push("script-src must not allow 'unsafe-eval'");
    else if (s === 'data:' || s === 'blob:') problems.push(`script-src must not allow ${s}`);
    else if (s === '*') problems.push('script-src must not allow the * wildcard');
    else problems.push(`script-src must not allow extra source ${s} (scheme/host/nonce/hash)`);
  }
  for (const d of ['default-src', 'img-src', 'connect-src']) {
    if (JSON.stringify(map[d]) !== JSON.stringify(["'none'"])) {
      problems.push(`${d} must be exactly 'none', got ${JSON.stringify(map[d])}`);
    }
  }
  for (const [d, srcs] of Object.entries(map)) {
    if (d !== 'style-src' && srcs.includes("'unsafe-inline'")) problems.push(`'unsafe-inline' is only allowed in style-src, found in ${d}`);
    if (srcs.includes("'unsafe-eval'")) problems.push(`'unsafe-eval' must not appear (found in ${d})`);
    if (srcs.includes('*')) problems.push(`wildcard source must not appear (found in ${d})`);
  }
  return problems;
}

// A deliberately small tag scanner: indexHTML is a fixed, hand-written document.
function tags(html, name) {
  const out = [];
  const re = new RegExp(`<${name}\\b([^>]*)>([\\s\\S]*?)(?=<|$)`, 'gi');
  for (const m of html.matchAll(re)) out.push({attrs: parseAttrs(m[1]), rawAttrs: m[1], text: m[2]});
  return out;
}

function parseAttrs(s) {
  const attrs = {};
  for (const m of s.matchAll(/([^\s="'<>\/]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?/g)) {
    attrs[m[1].toLowerCase()] = m[2] ?? m[3] ?? m[4] ?? '';
  }
  return attrs;
}

function inlineBlocks(html, name) {
  return [...html.matchAll(new RegExp(`<${name}\\b[^>]*>([\\s\\S]*?)</${name}\\s*>`, 'gi'))].map(m => m[1]);
}

function checkInlineStyleNeeded(csp, html) {
  const problems = [];
  const {map} = parseCSP(csp);
  const styles = inlineBlocks(html, 'style').filter(s => s.trim().length > 0);
  const hasStyleAttr = /\sstyle\s*=/i.test(html);
  for (const [d, srcs] of Object.entries(map)) {
    if (srcs.includes("'unsafe-inline'") && d !== 'style-src') problems.push(`'unsafe-inline' allowed outside style-src (${d})`);
  }
  if ((map['style-src'] ?? []).includes("'unsafe-inline'") && styles.length === 0 && !hasStyleAttr) {
    problems.push("style-src allows 'unsafe-inline' but indexHTML has no inline <style> (or style=) any more: drop 'unsafe-inline' from the CSP");
  }
  if (!(map['style-src'] ?? []).includes("'unsafe-inline'") && (styles.length > 0 || hasStyleAttr)) {
    problems.push("indexHTML has inline styles but style-src no longer allows 'unsafe-inline'");
  }
  return problems;
}

function checkHTMLStructure(csp, html) {
  const problems = [];
  const metas = tags(html, 'meta').filter(t => (t.attrs['http-equiv'] ?? '').toLowerCase() === 'content-security-policy');
  if (metas.length !== 1) problems.push(`expected exactly one CSP <meta http-equiv>, found ${metas.length}`);
  else if (metas[0].attrs.content !== csp) problems.push(`meta CSP content ${JSON.stringify(metas[0].attrs.content)} != csp ${JSON.stringify(csp)}`);

  const scripts = tags(html, 'script');
  if (scripts.length !== 1) problems.push(`expected exactly one <script> element, found ${scripts.length}`);
  for (const s of scripts) {
    if (s.attrs.type !== 'module') problems.push(`<script> type is ${JSON.stringify(s.attrs.type)}, expected "module"`);
    if (s.attrs.src !== './host.mjs') problems.push(`<script> src is ${JSON.stringify(s.attrs.src)}, expected "./host.mjs"`);
  }
  for (const body of inlineBlocks(html, 'script')) {
    if (body.trim() !== '') problems.push('inline <script> body is not allowed');
  }

  const handlers = html.match(/\son[a-z]+\s*=/gi) ?? [];
  if (handlers.length) problems.push(`inline event handler attributes are not allowed: ${handlers.map(h => h.trim()).join(', ')}`);
  if (/javascript:/i.test(html)) problems.push('javascript: URLs are not allowed');
  for (const m of html.matchAll(/\s(src|href|action)\s*=\s*(?:"([^"]*)"|'([^']*)')/gi)) {
    const v = m[2] ?? m[3];
    if (/^\s*(?:https?|wss?|data|blob|ftp|file):/i.test(v) || v.startsWith('//')) problems.push(`remote/data URL in ${m[1]}: ${v}`);
  }

  const links = tags(html, 'link').filter(t => (t.attrs.rel ?? '').toLowerCase() === 'stylesheet');
  if (links.length !== 1) problems.push(`expected exactly one <link rel=stylesheet>, found ${links.length}`);
  else if (links[0].attrs.href !== './styles.css') problems.push(`stylesheet href is ${JSON.stringify(links[0].attrs.href)}, expected "./styles.css"`);
  if (tags(html, 'link').length !== links.length) problems.push('unexpected <link> element that is not a stylesheet');
  for (const name of ['iframe', 'frame', 'object', 'embed', 'img', 'form', 'base']) {
    if (tags(html, name).length) problems.push(`unexpected <${name}> element`);
  }
  return problems;
}

function checkLocalRefs(html, allowedAssets) {
  const problems = [];
  const ok = new Set(['host.mjs', 'index.html', ...allowedAssets]);
  const refs = [...html.matchAll(/\s(?:src|href)\s*=\s*(?:"([^"]*)"|'([^']*)')/gi)].map(m => m[1] ?? m[2]);
  for (const ref of refs) {
    const m = /^\.\/([A-Za-z0-9_.-]+)$/.exec(ref);
    if (!m) problems.push(`reference ${JSON.stringify(ref)} is not a './<flat-name>' local path`);
    else if (!ok.has(m[1])) problems.push(`reference ${ref} is not host.mjs, index.html or in allowedAssets`);
  }
  return problems;
}

// Ids host.mjs may leave unlooked-up: the wrapper that groups the buttons.
const UNUSED_ID_ALLOWLIST = new Set(['host-controls']);

function checkIds(html, hostJs) {
  const problems = [];
  const declared = new Map();
  for (const m of html.matchAll(/\sid\s*=\s*"([^"]*)"/g)) declared.set(m[1], (declared.get(m[1]) ?? 0) + 1);
  const looked = new Set([...hostJs.matchAll(/document\.getElementById\(\s*'([^']+)'\s*\)/g)].map(m => m[1]));
  if (looked.size === 0) problems.push('host.mjs looks up no ids via getElementById (extraction broken?)');
  for (const id of looked) {
    const n = declared.get(id) ?? 0;
    if (n !== 1) problems.push(`host.mjs looks up #${id} but indexHTML declares it ${n} times`);
  }
  for (const [id, n] of declared) {
    if (n > 1) problems.push(`duplicate id ${id} (${n} times)`);
    if (!looked.has(id) && !UNUSED_ID_ALLOWLIST.has(id)) problems.push(`id ${id} is declared but never looked up by host.mjs and not allowlisted`);
  }
  return problems;
}

// ---- the real contract --------------------------------------------------------

const CSP = extractCSP(SWIFT_SRC);
const HTML = extractIndexHTML(SWIFT_SRC, CSP);
const HOST_JS = extractHostMJS(SWIFT_SRC);
const ALLOWED = extractAllowedAssets(SWIFT_SRC);

test('extraction is faithful: csp is non-empty and substituted into indexHTML', () => {
  assert.ok(CSP.length > 0);
  assert.ok(HTML.startsWith('<!doctype html>'), 'indexHTML should start with a doctype');
  assert.ok(HTML.includes(CSP));
});

test('CSP is exactly the pinned directive set', () => {
  assert.deepEqual(parseCSP(CSP).map, EXPECTED_CSP);
  assert.deepEqual(checkCSPExact(CSP), []);
});

test('CSP invariants: no script weakening, everything else locked to none', () => {
  assert.deepEqual(checkCSPInvariants(CSP), []);
});

test("the only 'unsafe-inline' allowance is style-src and the inline <style> needs it", () => {
  assert.deepEqual(checkInlineStyleNeeded(CSP, HTML), []);
});

test('indexHTML structure: meta CSP == csp, one module script, no inline code or remote URLs', () => {
  assert.deepEqual(checkHTMLStructure(CSP, HTML), []);
});

test('every src/href is a flat local name that is served', () => {
  assert.deepEqual(checkLocalRefs(HTML, ALLOWED), []);
  // Not vacuous: both the stylesheet and host.mjs are referenced.
  assert.ok(HTML.includes('./styles.css') && HTML.includes('./host.mjs'));
});

test('element ids: host.mjs lookups exist exactly once; no stray ids', () => {
  assert.deepEqual(checkIds(HTML, HOST_JS), []);
  for (const id of ['app', 'import-btn', 'live-btn', 'import-file']) {
    assert.ok(HOST_JS.includes(`getElementById('${id}')`), `host.mjs no longer looks up #${id}`);
  }
});

// ---- negative controls: the checkers provably detect drift --------------------

const GOOD_CSP = CSP;
const withDirective = (csp, from, to) => {
  assert.ok(csp.includes(from), `fixture drift: ${from} not in csp`);
  return csp.replace(from, to);
};
const anyProblem = (...lists) => lists.flat();

test('negative control: loosened or incomplete CSPs are reported', () => {
  const cases = [
    ["connect-src *", withDirective(GOOD_CSP, "connect-src 'none'", 'connect-src *'), /connect-src/],
    ["script 'unsafe-inline'", withDirective(GOOD_CSP, "script-src 'self'", "script-src 'self' 'unsafe-inline'"), /script-src must not allow 'unsafe-inline'/],
    ["script 'unsafe-eval'", withDirective(GOOD_CSP, "script-src 'self'", "script-src 'self' 'unsafe-eval'"), /unsafe-eval/],
    ['script https host', withDirective(GOOD_CSP, "script-src 'self'", "script-src 'self' https://evil.example"), /extra source/],
    ['script data:', withDirective(GOOD_CSP, "script-src 'self'", "script-src 'self' data:"), /data:/],
    ['img-src data:', withDirective(GOOD_CSP, "img-src 'none'", 'img-src data:'), /img-src/],
    ['default-src self', withDirective(GOOD_CSP, "default-src 'none'", "default-src 'self'"), /default-src/],
    ['missing base-uri', withDirective(GOOD_CSP, "; base-uri 'none'", ''), /base-uri is missing/],
    ['extra directive', `${GOOD_CSP}; form-action *`, /unexpected CSP directive form-action/],
    ['duplicate directive', `${GOOD_CSP}; img-src 'none'`, /duplicate CSP directive/],
  ];
  for (const [label, csp, re] of cases) {
    const problems = anyProblem(checkCSPExact(csp), checkCSPInvariants(csp));
    assert.ok(problems.length > 0, `${label}: not detected`);
    assert.ok(problems.some(p => re.test(p)), `${label}: expected ${re}, got ${JSON.stringify(problems)}`);
  }
  // The good CSP stays clean (control for the controls).
  assert.deepEqual(anyProblem(checkCSPExact(GOOD_CSP), checkCSPInvariants(GOOD_CSP)), []);
});

test("negative control: unneeded or misplaced 'unsafe-inline' is reported", () => {
  const noStyle = HTML.replace(/<style>[\s\S]*?<\/style>/, '');
  assert.notEqual(noStyle, HTML, 'fixture drift: no <style> block to remove');
  assert.ok(checkInlineStyleNeeded(GOOD_CSP, noStyle).some(p => /drop 'unsafe-inline'/.test(p)));
  const scriptInline = withDirective(GOOD_CSP, "script-src 'self'", "script-src 'self' 'unsafe-inline'");
  assert.ok(checkInlineStyleNeeded(scriptInline, HTML).some(p => /outside style-src/.test(p)));
  const strictStyle = withDirective(GOOD_CSP, "style-src 'self' 'unsafe-inline'", "style-src 'self'");
  assert.ok(checkInlineStyleNeeded(strictStyle, HTML).some(p => /no longer allows/.test(p)));
});

test('negative control: HTML structure drift is reported', () => {
  const mutate = (label, fn, re) => {
    const html = fn(HTML);
    assert.notEqual(html, HTML, `${label}: fixture drift, mutation was a no-op`);
    const problems = checkHTMLStructure(GOOD_CSP, html);
    assert.ok(problems.some(p => re.test(p)), `${label}: expected ${re}, got ${JSON.stringify(problems)}`);
  };
  mutate('inline script', h => h.replace('</body>', '<script type="module">alert(1)</script></body>'), /exactly one <script>|inline <script>/);
  mutate('inline body on host script', h => h.replace('src="./host.mjs"></script>', 'src="./host.mjs">alert(1)</script>'), /inline <script> body/);
  mutate('onclick attribute', h => h.replace('id="import-btn"', 'id="import-btn" onclick="x()"'), /inline event handler/);
  mutate('remote script src', h => h.replace('src="./host.mjs"', 'src="https://evil.example/x.mjs"'), /remote\/data URL|expected "\.\/host\.mjs"/);
  mutate('javascript: url', h => h.replace('href="./styles.css"', 'href="javascript:alert(1)"'), /javascript:/);
  mutate('classic script type', h => h.replace('type="module" ', ''), /expected "module"/);
  mutate('meta CSP diverges', h => h.replace("connect-src 'none'", 'connect-src *'), /meta CSP content/);
  mutate('meta CSP removed', h => h.replace(/<meta http-equiv="Content-Security-Policy"[^>]*>/, ''), /exactly one CSP <meta/);
  mutate('second stylesheet', h => h.replace('</head>', '<link rel="stylesheet" href="./other.css"></head>'), /exactly one <link rel=stylesheet>/);
  mutate('iframe', h => h.replace('</body>', '<iframe src="./index.html"></iframe></body>'), /unexpected <iframe>/);
  mutate('data url', h => h.replace('</body>', '<a href="data:text/html,x">x</a></body>'), /remote\/data URL/);
});

test('negative control: unserved or non-flat references are reported', () => {
  const bad = HTML.replace('href="./styles.css"', 'href="./nope.css"');
  assert.ok(checkLocalRefs(bad, ALLOWED).some(p => /nope\.css/.test(p)));
  const nested = HTML.replace('href="./styles.css"', 'href="./sub/styles.css"');
  assert.ok(checkLocalRefs(nested, ALLOWED).some(p => /flat-name/.test(p)));
  const abs = HTML.replace('src="./host.mjs"', 'src="/host.mjs"');
  assert.ok(checkLocalRefs(abs, ALLOWED).some(p => /flat-name/.test(p)));
  // An allowlist without styles.css no longer serves the stylesheet.
  const withoutCss = new Set([...ALLOWED].filter(n => n !== 'styles.css'));
  assert.ok(checkLocalRefs(HTML, withoutCss).some(p => /styles\.css/.test(p)));
});

test('negative control: id drift is reported', () => {
  const dup = HTML.replace('<div id="host-controls">', '<div id="host-controls"><span id="app"></span>');
  assert.notEqual(dup, HTML);
  assert.ok(checkIds(dup, HOST_JS).some(p => /#app.*2 times|duplicate id app/.test(p)));
  const renamed = HTML.replace('id="import-btn"', 'id="import-button"');
  const p1 = checkIds(renamed, HOST_JS);
  assert.ok(p1.some(p => /#import-btn.*0 times/.test(p)), JSON.stringify(p1));
  assert.ok(p1.some(p => /id import-button is declared but never looked up/.test(p)), JSON.stringify(p1));
  const extra = HTML.replace('<div id="app">', '<div id="stray"></div><div id="app">');
  assert.ok(checkIds(extra, HOST_JS).some(p => /id stray/.test(p)));
  const hostMissing = HOST_JS + "\ndocument.getElementById('ghost');\n";
  assert.ok(checkIds(HTML, hostMissing).some(p => /#ghost.*0 times/.test(p)));
  assert.ok(checkIds(HTML, '// nothing').some(p => /no ids/.test(p)));
});

test('negative control: extraction refuses unfaithful literals', () => {
  assert.throws(() => extractCSP('static let csp = "a \\(x) b"'), /no longer faithful/);
  assert.throws(() => extractCSP('nothing here'), /could not find/);
  const swift = 'indexHTML = """\n    <p>\\(other)</p>\n    """';
  assert.throws(() => extractIndexHTML(swift, 'c'), /other than/);
  assert.throws(() => extractIndexHTML('indexHTML = """\n<p>x</p>\n    """', 'c'), /not indented/);
});

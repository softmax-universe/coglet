// Actual Maker + Conversation + Chromium, with the 3D bears. Transport and auth are
// fixtures: a throwaway store, a loopback server, no service. Run:
// NODE_PATH=/tmp/avatar-test/node_modules node surfaces/browser-runtime/dev/avatar-options.test.mjs
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
import { createInterface } from 'node:readline';
const { chromium } = createRequire(import.meta.url)('playwright');
// Optional compiled Rust test driver exercises the actual Cogent entry point.
const guest = process.env.AVATAR_CHAT_GUEST && spawn(process.env.AVATAR_CHAT_GUEST,
  ['--exact', 'picture_tests::avatar_chat_browser_driver', '--nocapture'],
  { env: { ...process.env, AVATAR_CHAT_DRIVER: '1' }, stdio: ['pipe', 'pipe', 'inherit'] });
const guestLines = guest && createInterface({ input: guest.stdout })[Symbol.asyncIterator]();
async function guestChat(turn, name, arguments_) {
  guest.stdin.write(JSON.stringify({ turn, name, arguments: arguments_ }) + '\n');
  for (;;) {
    const { value, done } = await guestLines.next(); assert.equal(done, false);
    const at = value.indexOf('AVATAR_WITNESS ');
    if (at >= 0) return JSON.parse(value.slice(at + 15));
  }
}
const root = new URL('../', import.meta.url), models = mkdtempSync(`${tmpdir()}/bears-`);
execFileSync(process.execPath, [fileURLToPath(new URL('bear-models.mjs', import.meta.url)), models], { stdio: 'ignore' });
const child = spawn('python3', ['-B', '-u', '-c', `
import sys, tempfile, json
sys.path.insert(0, 'skills/avatar-maker')
from maker import Maker
from conversation import Conversation
from producer import Producer
with tempfile.TemporaryDirectory() as directory:
 a, b = Maker(directory, 'a'), Maker(directory, 'b')
 chats = {'a': Conversation(a), 'b': Conversation(b)}
 # One owner's Cogent in two conversations, as the host binds them.
 bound = {name: Producer(directory, 'a', 'cogent', name) for name in ('one', 'two')}
 try:
  for line in sys.stdin:
   try:
    r = json.loads(line); c = chats.get(r.get('owner'))
    if r['op'] == 'bound': result = bound[r['conversation']].request(r['name'], r['arguments'])
    elif r['op'] == 'request': result = c.request(r['name'], r['arguments'])
    elif r['op'] == 'select': result = c.select(r['candidate'], r['expected_revision'])
    elif r['op'] == 'undo': result = c.undo(r['expected_revision'])
    else: result = c.state()
    print(json.dumps({'ok': result}), flush=True)
   except ValueError:
    print(json.dumps({'error': 'refused'}), flush=True)
 finally:
  a.close(); b.close()
  for p in bound.values(): p.close()
`], { cwd: fileURLToPath(new URL('../../', root)), stdio: ['pipe', 'pipe', 'inherit'] });
const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
async function rpc(request) {
  child.stdin.write(JSON.stringify(request) + '\n');
  const { value, done } = await lines.next(); assert.equal(done, false);
  return JSON.parse(value);
}
const server = createServer(async (req, res) => {
  if (req.url === '/') return res.writeHead(200, { 'content-type': 'text/html' }).end(`<main id="options"></main>
    <script type="module">
      import { avatarOptions } from '/js/avatar-options.js';
      window.actions = [];
      window.options = avatarOptions(document.querySelector('main'), { person: async (op, body) => {
        actions.push(op);
        return window.personAction(op, body);
      }});
    </script>`);
  const path = req.url?.slice(1);
  if (!path?.startsWith('js/') || path.includes('..')) return res.writeHead(404).end();
  const model = /^js\/babybear\/models\/([\w-]+\.js)$/.exec(path);
  const data = await readFile(model ? `${models}/${model[1]}` : new URL(`web/${path}`, root)).catch(() => null);
  res.writeHead(data ? 200 : 404, { 'content-type': 'text/javascript' }).end(data);
});
server.listen(0, '127.0.0.1'); await once(server, 'listening');
const url = `http://127.0.0.1:${server.address().port}/`;
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
  args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
try {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  const errors = []; page.on('pageerror', e => errors.push(e.message));
  const requests = []; page.on('request', r => requests.push([r.method(), new URL(r.url()).pathname]));
  await page.exposeFunction('personAction', async (op, body) => {
    const reply = await rpc({ owner: 'a', op, ...body });
    if (reply.error) throw new Error(reply.error);
    return reply.ok;
  });
  await page.goto(url);
  await page.waitForFunction(() => window.options);
  // Somebody's saved choice and their active 3D face, which previews must leave alone.
  const face = () => page.evaluate(() => ({ pixels: activeFace.canvas.toDataURL(), look: activeFace.look.name,
    stored: JSON.stringify(localStorage), writes: window.writes }));
  await page.evaluate(async () => {
    localStorage.setItem('babybear-appearance-v1', '{"bear":5,"scheme":"mint"}');
    window.writes = 0;
    for (const name of ['setItem', 'removeItem', 'clear']) {
      const real = Storage.prototype[name];
      Storage.prototype[name] = function (...args) { window.writes++; return real.apply(this, args); };
    }
    const { Stage3D } = await import('/js/babybear/bear-stage.js');
    const canvas = document.createElement('canvas'); canvas.id = 'face'; canvas.width = canvas.height = 240;
    document.body.prepend(canvas);
    window.activeFace = new Stage3D(canvas); activeFace.select({ bear: 5, scheme: 'mint' });
    await activeFace.load(); activeFace.draw(activeFace.since, true);
  });
  const before = await face();
  // Every card of `host` drawn in 3D, as data URLs.
  await page.evaluate(() => {
    window.solid = async host => {
      const end = performance.now() + 30000;
      while (![...host.querySelectorAll('canvas')].every(c => c.dataset.renderer === '3d')) {
        if (performance.now() > end) throw Error('no 3D preview');
        await new Promise(resolve => setTimeout(resolve, 20));
      }
      return [...host.querySelectorAll('canvas')].map(c => c.toDataURL());
    };
  });
  const solid = () => page.evaluate(() => solid(document.querySelector('main')));
  // Lit fur and shadow give a 3D picture some 8000 colors or more, the flat bear about 2000.
  const shades = canvas => canvas.evaluate(c => {
    const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data, seen = new Set();
    for (let i = 0; i < d.length; i += 4) if (d[i + 3] === 255) seen.add(d[i] << 16 | d[i + 1] << 8 | d[i + 2]);
    return seen.size;
  });
  const answer = (await rpc({ owner: 'a', op: 'request', name: 'avatar_make', arguments: { brief: 'make main #123456' } })).ok;
  const cards = page.locator('main canvas');
  const flat = await page.evaluate(r => {
    options.show(r);
    return [...document.querySelectorAll('main canvas')].map(c => [c.dataset.renderer, c.toDataURL()]);
  }, answer);
  assert.deepEqual(flat.map(f => f[0]), ['compact', 'compact', 'compact'], 'flat bears stand in');
  const made3d = await solid();
  assert.equal(new Set(answer.candidates.map(c => c.candidate)).size, 3);
  assert.equal(new Set(made3d).size, 3, 'three distinct alternatives');
  for (const [i, name] of ['Biscuit', 'Pebble', 'Bramble'].entries()) {
    assert.notEqual(made3d[i], flat[i][1]);
    assert.match(await cards.nth(i).getAttribute('aria-label'), new RegExp(`^${name}: 3D preview.*Not installed`));
    assert.ok(await shades(cards.nth(i)) > 5000, `${name} is shaded`);
  }
  assert.deepEqual(requests.map(r => r[1]).filter(p => /\/models\/\d/.test(p)).sort(), // Pop is the active face.
    ['01-biscuit', '04-pebble', '05-pop', '07-bramble'].map(n => `/js/babybear/models/${n}.js`));
  if (process.argv[2]) await page.screenshot({ path: process.argv[2], fullPage: true });
  const first = made3d[0];
  assert.deepEqual((await rpc({ owner: 'a', op: 'state' })).ok, { revision: 0, selected: null });
  const candidate = answer.candidates[0].candidate;
  assert.ok((await rpc({ owner: 'b', op: 'request', name: 'avatar_preview', arguments: { candidate } })).error);
  assert.ok((await rpc({ owner: 'b', op: 'select', candidate, expected_revision: 0 })).error);
  const edit = (await rpc({ owner: 'a', op: 'request', name: 'avatar_edit', arguments: { candidate, brief: 'change main #abcdef' } })).ok;
  await page.evaluate(r => options.show(r), edit);
  assert.notEqual((await solid())[0], first, 'follow-up revision changes rendered 3D pixels');
  // Conversations of one Cogent do not see each other's candidates.
  const bound = (conversation, name, arguments_) => rpc({ op: 'bound', conversation, name, arguments: arguments_ });
  const mine = (await bound('one', 'avatar_make', {})).ok.candidates[0].candidate;
  assert.ok((await bound('one', 'avatar_preview', { candidate: mine })).ok);
  assert.ok((await bound('two', 'avatar_preview', { candidate: mine })).error);
  assert.ok((await bound('two', 'avatar_edit', { candidate: mine, brief: 'change main #abcdef' })).error);
  // A type that the browser cannot draw says so, and never passes for another bear.
  const unsupported = await page.evaluate(async response => {
    const other = structuredClone(response.candidates[0]); other.visual.avatar = 'dragon';
    options.show({ ...response, candidates: [other, response.candidates[0]] });
    await solid(document.querySelector('main'));
    return [...document.querySelectorAll('main section')].map(s =>
      [s.querySelectorAll('canvas, button').length, s.textContent]);
  }, edit);
  assert.deepEqual(unsupported[0], [0, 'No preview: this type of avatar is not supported here. Not installed.']);
  assert.equal(unsupported[1][0], 2);
  await page.evaluate(async r => { options.show(r); await solid(document.querySelector('main')); }, edit);
  await page.getByRole('button', { name: 'Select Biscuit authoring choice' }).evaluate(b => b.click());
  assert.deepEqual(await page.evaluate(() => actions), [], 'synthetic model event cannot select');
  await page.getByRole('button', { name: 'Select Biscuit authoring choice' }).click();
  await page.getByRole('status').filter({ hasText: 'Selected this private' }).waitFor();
  const selected = (await rpc({ owner: 'a', op: 'state' })).ok;
  assert.equal(selected.selected.candidate, edit.candidates[0].candidate);
  assert.equal(selected.revision, 1);
  assert.ok((await rpc({ owner: 'a', op: 'select', candidate, expected_revision: 0 })).error);
  await page.getByRole('button', { name: 'Undo avatar selection' }).click();
  await page.getByRole('status').filter({ hasText: 'No authoring choice selected' }).waitFor();
  assert.deepEqual((await rpc({ owner: 'a', op: 'state' })).ok, { revision: 2, selected: null });
  assert.deepEqual((await rpc({ owner: 'b', op: 'state' })).ok, { revision: 0, selected: null });
  await page.evaluate(async response => {
    options.clear();
    const { avatarOptions } = await import('/js/avatar-options.js');
    window.heldHost = document.createElement('div'); document.body.append(heldHost);
    window.late = avatarOptions(heldHost, { person: () => new Promise(resolve => { window.releaseLate = resolve; }) });
    late.show(response);
  }, edit);
  await page.locator('body > div button').first().click();
  await page.evaluate(() => {
    late.clear();
    releaseLate({ revision: 1, selected: { candidate: 'old-owner' } });
  });
  await page.waitForTimeout(20);
  assert.equal(await page.locator('body > div').textContent(), 'Undo avatar selection');
  assert.equal(await page.locator('body > div canvas').count(), 0);
  // Real Connect consumer, using actual Maker responses through the existing fixture RPC.
  await page.exposeFunction('connectRequest', async body => {
    const reply = await rpc({ owner: 'a', op: 'request', ...body });
    if (reply.error) throw new Error(reply.error);
    return reply.ok;
  });
  await page.evaluate(async () => {
    const { avatarConversation } = await import('/js/avatar-conversation.js');
    window.connectHost = document.createElement('div'); document.body.append(connectHost);
    window.paths = [];
    window.connectOptions = avatarConversation(connectHost, { conversation: 'chat-1', call: async (method, path, body) => {
      paths.push([method, path]);
      const data = await connectRequest(body);
      return { ok: true, json: async () => data };
    }});
  });
  await page.getByRole('textbox', { name: 'Avatar brief' }).fill('make main #123456');
  await page.getByRole('button', { name: 'Make or revise private options' }).click();
  await page.waitForFunction(() => connectHost.querySelectorAll('canvas').length === 3);
  await page.evaluate(() => solid(connectHost));
  assert.equal(await page.locator('body > div').last().locator('canvas').count(), 3);
  assert.ok(await page.locator('body > div').last().getByRole('button', { name: 'Select Biscuit authoring choice' }).isDisabled());
  const beforeRevision = await page.locator('body > div').last().locator('canvas').first().evaluate(c => c.toDataURL());
  await page.getByRole('combobox', { name: 'Avatar to revise' }).selectOption({ index: 1 });
  await page.getByRole('textbox', { name: 'Avatar brief' }).fill('change main #abcdef');
  await page.getByRole('button', { name: 'Make or revise private options' }).click();
  await page.waitForFunction(() => connectHost.querySelectorAll('canvas').length === 1);
  assert.notEqual((await page.evaluate(() => solid(connectHost)))[0], beforeRevision);
  assert.deepEqual(await page.evaluate(() => paths), [['POST', '/avatar-conversation/chat-1'], ['POST', '/avatar-conversation/chat-1']]);
  await page.evaluate(async () => {
    const { avatarConversation } = await import('/js/avatar-conversation.js');
    connectOptions.close();
    window.stale = avatarConversation(connectHost, { conversation: 'chat-2', call: () => new Promise(resolve => { window.deliver = resolve; }) });
    window.pending = stale.request('avatar_make', {});
    stale.close();
  });
  await page.evaluate(async response => { deliver({ ok: true, json: async () => response }); await pending; }, answer);
  assert.equal(await page.evaluate(() => connectHost.childElementCount), 0, 'closed session discards held response');
  if (guest) {
    await page.exposeFunction('guestChat', guestChat);
    await page.evaluate(async () => {
      const { avatarConversation } = await import('/js/avatar-conversation.js');
      window.chatHost = document.createElement('div'); document.body.append(chatHost);
      window.chat = avatarConversation(chatHost, { conversation: 'guest-chat', call: async (method, path, body) => {
        const data = await connectRequest(body); return { ok: true, json: async () => data };
      }});
      window.chatTurn = async (text, name, args) => {
        const witness = await guestChat({ text, avatar: chat.scope() }, name, args);
        if (witness.request.tools.length !== 4) throw Error('missing real guest tools');
        await chat.deliver(witness.delivered.avatar);
        await solid(chatHost);
      };
      await chatTurn('Make me a blue avatar', 'avatar_make', { brief: 'make main #123456' });
    });
    assert.equal(await page.evaluate(() => chatHost.querySelectorAll('canvas').length), 3);
    const made = await page.evaluate(() => chatHost.querySelector('canvas').toDataURL());
    await page.evaluate(async () => {
      const candidate = chat.scope().candidates[0];
      await chatTurn('Make it lighter', 'avatar_edit', { candidate, brief: 'change main #abcdef' });
    });
    assert.notEqual(await page.evaluate(() => chatHost.querySelector('canvas').toDataURL()), made);
    await page.evaluate(async () => {
      const before = chatHost.querySelector('canvas').toDataURL();
      await chat.deliver({ conversation: 'another-chat', calls: [{ name: 'avatar_make', arguments: {} }] });
      if (chatHost.querySelector('canvas').toDataURL() !== before) throw Error('cross-session delivery');
      chat.close();
    });
    assert.equal(await page.evaluate(() => chatHost.childElementCount), 0);
    // A producer failure is not retried and retires candidate references.
    await page.evaluate(async () => {
      const { avatarConversation } = await import('/js/avatar-conversation.js');
      let calls = 0;
      const failed = avatarConversation(chatHost, { conversation: 'failed-chat', call: async () => { calls++; throw Error('producer unavailable'); } });
      await failed.deliver({ conversation: 'failed-chat', calls: [{ name: 'avatar_make', arguments: {} }] });
      if (calls !== 1 || failed.scope().candidates.length) throw Error('failure retried or retained candidates');
      if (!chatHost.textContent.includes('No automatic retry')) throw Error('missing uncertainty');
      failed.close();
    });
    guest.stdin.end();
  }
  assert.deepEqual(await face(), before, 'no saved-choice write and no takeover of the active face');
  assert.deepEqual(requests.filter(([method]) => method !== 'GET'), []);
  assert.deepEqual(requests.filter(([, path]) => path.includes('appearance')), []);

  // Teardown while the models are still on their way: nothing is drawn afterwards.
  for (const teardown of ['close', 'clear', 'replace']) {
    const late = await browser.newPage();
    late.on('pageerror', e => errors.push(e.message));
    const held = []; let asked;
    const wanted = new Promise(resolve => { asked = resolve; });
    await late.route('**/models/01-*', route => { held.push(route); asked(); });
    await late.goto(url);
    await late.evaluate(async response => {
      const { avatarConversation } = await import('/js/avatar-conversation.js');
      const { avatarOptions } = await import('/js/avatar-options.js');
      window.host = document.createElement('div'); document.body.append(host);
      window.view = avatarOptions(host, {});
      window.session = avatarConversation(host, { conversation: 'late',
        call: async () => ({ ok: true, json: async () => response }) });
    }, answer);
    await late.evaluate(async ([teardown, response]) => {
      if (teardown === 'close') await session.request('avatar_make', {});
      else view.show(response);
      window.old = [...host.querySelectorAll('canvas')];
    }, [teardown, answer]);
    await wanted;
    const stale = await late.evaluate(([teardown, response]) => {
      if (teardown === 'close') session.close();
      else if (teardown === 'clear') view.clear();
      else view.show({ ...response, candidates: [] });
      return old.map(c => c.toDataURL());
    }, [teardown, answer]);
    assert.equal(stale.length, 3);
    const arrived = late.waitForResponse('**/models/01-*');
    for (const route of held) await route.continue();
    await arrived; await late.waitForTimeout(500);
    assert.deepEqual(await late.evaluate(() => old.map(c => [c.dataset.renderer, c.toDataURL()])),
      stale.map(s => ['compact', s]), teardown);
    assert.equal(await late.locator('canvas').count(), 0);
    await late.close();
  }

  // No WebGL2: the flat color bear, and the card says so.
  const plain = await browser.newPage();
  plain.on('pageerror', e => errors.push(e.message));
  await plain.addInitScript(() => {
    const get = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (kind, o) { return kind === 'webgl2' ? null : get.call(this, kind, o); };
  });
  await plain.goto(url);
  await plain.evaluate(async response => {
    const { avatarOptions } = await import('/js/avatar-options.js');
    avatarOptions(document.querySelector('main'), {}).show(response);
  }, answer);
  await plain.getByText('3D is unavailable, flat color preview only').nth(2).waitFor();
  assert.deepEqual(await plain.locator('canvas').evaluateAll(c => c.map(x => x.dataset.renderer)), ['compact', 'compact', 'compact']);
  assert.deepEqual(await plain.locator('canvas').evaluateAll(c => c.map(x => x.toDataURL())), flat.map(f => f[1]));
  assert.deepEqual(errors, []);
  console.log(`PASS request → private 3D previews → revision → person selection → undo; isolation, teardown, fallbacks${guest ? '; guest' : ''}`);
} finally {
  await browser.close(); server.closeAllConnections(); server.close(); child.stdin.end(); guest?.stdin.end();
  rmSync(models, { recursive: true, force: true });
}

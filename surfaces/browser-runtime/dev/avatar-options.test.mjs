// Actual Maker + Conversation + Chromium canvas. Transport/auth are fixture-only.
// NODE_PATH=/tmp/avatar-test/node_modules node surfaces/browser-runtime/dev/avatar-options.test.mjs
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { spawn } from 'node:child_process';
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
const root = new URL('../', import.meta.url);
const child = spawn('python3', ['-B', '-u', '-c', `
import sys, tempfile, json
sys.path.insert(0, 'skills/avatar-maker')
from maker import Maker
from conversation import Conversation
with tempfile.TemporaryDirectory() as directory:
 a, b = Maker(directory, 'a'), Maker(directory, 'b')
 chats = {'a': Conversation(a), 'b': Conversation(b)}
 try:
  for line in sys.stdin:
   try:
    r = json.loads(line); c = chats[r['owner']]
    if r['op'] == 'request': result = c.request(r['name'], r['arguments'])
    elif r['op'] == 'select': result = c.select(r['candidate'], r['expected_revision'])
    elif r['op'] == 'undo': result = c.undo(r['expected_revision'])
    else: result = c.state()
    print(json.dumps({'ok': result}), flush=True)
   except ValueError:
    print(json.dumps({'error': 'refused'}), flush=True)
 finally:
  a.close(); b.close()
`], { stdio: ['pipe', 'pipe', 'inherit'] });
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
  const data = await readFile(new URL(`web/${path}`, root)).catch(() => null);
  res.writeHead(data ? 200 : 404, { 'content-type': 'text/javascript' }).end(data);
});
server.listen(0, '127.0.0.1'); await once(server, 'listening');
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  const errors = []; page.on('pageerror', e => errors.push(e.message));
  await page.exposeFunction('personAction', async (op, body) => {
    const reply = await rpc({ owner: 'a', op, ...body });
    if (reply.error) throw new Error(reply.error);
    return reply.ok;
  });
  await page.goto(`http://127.0.0.1:${server.address().port}`);
  await page.waitForFunction(() => window.options);
  const answer = (await rpc({ owner: 'a', op: 'request', name: 'avatar_make', arguments: { brief: 'make main #123456' } })).ok;
  await page.evaluate(r => options.show(r), answer);
  assert.equal(await page.locator('canvas').count(), 3);
  const pixels = () => page.locator('canvas').first().evaluate(c => c.toDataURL());
  const first = await pixels();
  const coloredPixels = await page.locator('canvas').first().evaluate(c => {
    const d = c.getContext('2d').getImageData(0, 0, 240, 240).data;
    let n = 0; for (let i = 3; i < d.length; i += 4) if (d[i]) n++; return n;
  });
  assert.ok(coloredPixels > 5000);
  assert.deepEqual((await rpc({ owner: 'a', op: 'state' })).ok, { revision: 0, selected: null });
  const candidate = answer.candidates[0].candidate;
  assert.ok((await rpc({ owner: 'b', op: 'request', name: 'avatar_preview', arguments: { candidate } })).error);
  assert.ok((await rpc({ owner: 'b', op: 'select', candidate, expected_revision: 0 })).error);
  const edit = (await rpc({ owner: 'a', op: 'request', name: 'avatar_edit', arguments: { candidate, brief: 'change main #abcdef' } })).ok;
  await page.evaluate(r => options.show(r), edit);
  assert.notEqual(await pixels(), first, 'follow-up revision changes rendered pixels');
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
  assert.equal(await page.locator('canvas').count(), 0);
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
  assert.equal(await page.locator('body > div').last().locator('canvas').count(), 3);
  assert.ok(await page.locator('body > div').last().getByRole('button', { name: 'Select Biscuit authoring choice' }).isDisabled());
  const beforeRevision = await page.locator('body > div').last().locator('canvas').first().evaluate(c => c.toDataURL());
  await page.getByRole('combobox', { name: 'Avatar to revise' }).selectOption({ index: 1 });
  await page.getByRole('textbox', { name: 'Avatar brief' }).fill('change main #abcdef');
  await page.getByRole('button', { name: 'Make or revise private options' }).click();
  await page.waitForFunction(() => connectHost.querySelectorAll('canvas').length === 1);
  assert.notEqual(await page.locator('body > div').last().locator('canvas').first().evaluate(c => c.toDataURL()), beforeRevision);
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
  assert.deepEqual(errors, []);
  console.log('PASS request → private canvas → revision → person selection → undo; owner isolation');
} finally {
  await browser.close(); server.close(); child.stdin.end(); guest?.stdin.end();
}

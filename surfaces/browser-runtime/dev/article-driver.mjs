#!/usr/bin/env node
// JSON-line evaluation driver for the app's bundled Chrome graph, without a service.
import {readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {createRequire} from 'node:module';

const {chromium} = createRequire(import.meta.url)('playwright');
const web = new URL('../build/web/', import.meta.url);
const bundle = new URL('../../../crates/coglet-hub/src/app_presence/chrome/', import.meta.url);
const pack = new URL('../../../crates/coglet-llm/src/computer/browser.pack.json', import.meta.url);
const lines = createInterface({input: process.stdin});
const input = lines[Symbol.asyncIterator]();
const read = async () => {
  const {value, done} = await input.next();
  if (done) throw new Error('evaluation input closed');
  return JSON.parse(value);
};
const send = value => process.stdout.write(`${JSON.stringify(value)}\n`);
const request = await read();
// This driver is deliberately not a provider client. The harness supplies a local scripted model.
const endpoint = new URL(request.endpoint);
if (endpoint.protocol !== 'http:' || endpoint.hostname !== '127.0.0.1') {
  throw new Error('the scripted model must be on loopback');
}
const server = createServer(({url}, response) => {
  try {
    if (url === '/') return response.end('<!doctype html>');
    if (url.includes('..') || (!/^\/js\/[a-zA-Z0-9/_.-]+\.js$/.test(url) && url !== '/core.wasm' && url !== '/coglets.wasm')) {
      return response.writeHead(404).end();
    }
    const file = url === '/coglets.wasm' ? new URL('coglets.wasm', bundle) : new URL(`.${url}`, web);
    response.writeHead(200, {'content-type': url.endsWith('.wasm') ? 'application/wasm' : 'text/javascript'}).end(readFileSync(file));
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');
let browser;
try {
  browser = await chromium.launch({executablePath: process.env.CHROMIUM_PATH || undefined});
  const page = await browser.newPage();
  await page.exposeFunction('outside', async (capability, args, by) => {
    if (capability === 'model.chat') {
      const response = await fetch(endpoint, {method: 'POST', body: JSON.stringify({...args, model: request.model}),
        headers: {'content-type': 'application/json'}, redirect: 'error', signal: AbortSignal.timeout(30_000)});
      if (!response.ok) throw new Error(`scripted model: ${response.status}`);
      return response.json();
    }
    send({call: capability, args, by});
    return (await read()).result;
  });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const skills = JSON.parse(readFileSync(pack));
  const members = JSON.parse(readFileSync(new URL('graph.json', bundle))).map(({path, role, may, knows}) => ({
    path, knows, may: may.filter(c => c === 'model.chat' || request.catalog.includes(c)),
    files: {'role.json': role, ...(role === 'library' && {'skills.json': skills})},
  }));
  const message = await page.evaluate(async ({members, request}) => {
    const {openGraph, CallFailure} = await import('/js/graph.js');
    const wasm = await (await fetch('/coglets.wasm')).arrayBuffer();
    return openGraph({wasm, members}).run({to: '/front', kind: 'ask', body: {
      text: request.text, offered: request.catalog, first: request.first,
      until_us: (Date.now() + 60_000) * 1000,
    }}, async (capability, args, by) => {
      const result = await window.outside(capability, args, by);
      if (result?.error) throw new CallFailure(result.error);
      return result;
    }, AbortSignal.timeout(60_000));
  }, {members, request});
  send(message.kind === 'answer' ? {answer: message.body.text} : {failed: message.body.reason});
} finally {
  lines.close();
  await browser?.close();
  server.closeAllConnections();
  server.close();
}

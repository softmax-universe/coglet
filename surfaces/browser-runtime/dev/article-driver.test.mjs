import assert from 'node:assert/strict';
import {test} from 'node:test';
import {spawnSync} from 'node:child_process';

// Rejection happens before a browser or server starts, and cannot contact a provider.
for (const endpoint of ['https://example.com/chat', 'http://example.com/chat', 'https://127.0.0.1/chat']) {
  test(`scripted driver rejects ${endpoint}`, () => {
    const child = spawnSync(process.execPath, [new URL('article-driver.mjs', import.meta.url).pathname], {
      input: JSON.stringify({endpoint}) + '\n', encoding: 'utf8', timeout: 5000,
    });
    assert.equal(child.status, 1);
    assert.match(child.stderr, /the scripted model must be on loopback/);
    assert.equal(child.stdout, '');
  });
}

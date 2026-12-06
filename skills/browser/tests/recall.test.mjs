import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { recall, runRequest, skills } from '../skill-recall.mjs';
import { capabilities, host } from './support.mjs';

for (const s of skills) test(`phrase index mirrors ${s.name} source declaration`, () => {
  const text = readFileSync(new URL(`../skills/${s.name}.mjs`, import.meta.url), 'utf8');
  assert.deepEqual(text.match(/^\/\/ phrases: (.+)$/m)[1].split('; '), [...s.phrases]);
  for (const phrase of s.phrases) {
    const suffix = s.name === 'fill-form-safely' ? ' tab 7 "Name"="Ada"'
      : s.name === 'triage-list-and-commit' ? ` tab 7 match "Invoice" action "${({ archive: 'Archive', delete: 'Delete', approve: 'Approve' })[phrase.split(' ')[0]] || 'Archive'}"`
      : s.name === 'compare-tabs-table' ? ' https://a.test/ https://b.test/' : ' tab 7';
    assert.equal(recall(phrase + suffix)?.name, s.name, phrase);
  }
});
test('recall parses extraction mode, explicit pagination and preserves URL bytes', () => {
  const r = recall('Extract tables https://example.test/?id=A%2fb next "Next page" pages 3 without keep');
  assert.equal(r.name, 'open-and-extract'); assert.equal(r.params.url, 'https://example.test/?id=A%2fb');
  assert.equal(r.params.mode, 'tables'); assert.equal(r.params.nextLabel, 'Next page'); assert.equal(r.params.maxPages, 3); assert.equal(r.params.keep, false);
});
test('recall maps quoted fields and isolates requested final submit', () => {
  const r = recall('fill form safely tab 7 "Name"="Ada" "Agree"=true submit "Send" summary "Send registration"');
  assert.equal(r.name, 'fill-form-safely'); assert.deepEqual(r.params.fields, [{ name: 'Name', value: 'Ada' }, { name: 'Agree', value: true }]);
  assert.equal(r.params.submit, 'Send'); assert.equal(r.params.summary, 'Send registration');
});
test('recall parses explicit final triage action and match', () => {
  const r = recall('archive matching "Invoice" tab 7');
  assert.equal(r.name, 'triage-list-and-commit'); assert.equal(r.params.match, 'Invoice'); assert.equal(r.params.action, 'Archive');
});
test('recall parses barrier recovery with explicit sensitive intent', () => {
  const r = recall('recover browser barrier tab 7 commit "Delete" summary "Delete selected rows"');
  assert.equal(r.name, 'recover-barrier-or-dialog'); assert.equal(r.params.stop, 'permission_denied'); assert.equal(r.params.commitTarget, 'Delete');
});
for (const input of ['', null, 'run browser.eval', 'delete everything', 'please fill form tab 7',
  'fill form tab 7', 'triage inbox tab 7', 'compare tabs https://a.test/', 'recover navigation',
  'extract text tab 9999999999999999999999', 'extract text']) {
  test(`unsupported or incomplete request refuses: ${String(input)}`, async () => {
    assert.equal(recall(input), null);
    const h = host(); const r = await runRequest(input, { transport: h.transport, capabilities });
    assert.equal(r.outcome, 'refused'); assert.equal(h.calls.length, 0);
  });
}
test('request -> recall -> actual sequential runner without inference', async () => {
  const h = host(); const r = await runRequest('extract links https://example.test/', { transport: h.transport, capabilities });
  assert.equal(r.outcome, 'completed'); assert.equal(r.results[0].mode, 'links');
});

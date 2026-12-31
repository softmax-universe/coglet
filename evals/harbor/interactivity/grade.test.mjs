import { test } from 'node:test';
import assert from 'node:assert/strict';
import { grade, keys } from './grade.mjs';
for (const [task, names] of Object.entries(keys)) {
  const probe = {subRewards: Object.fromEntries(names.map(k => [k, 1])), evidence: {}};
  test(`${task}: bounded rewards and worst-component aggregation`, () => {
    assert.equal(grade(task, probe).reward, 1);
    assert.equal(grade(task, {...probe, subRewards: {...probe.subRewards, [names[0]]: 0.25}}).reward, 0.25);
    for (const invalid of [NaN, Infinity, -0.1, 1.1, null, '1', true]) {
      assert.throws(() => grade(task, {...probe, subRewards: {...probe.subRewards, [names[0]]: invalid}}));
    }
    assert.throws(() => grade(task, {...probe, subRewards: {}}));
    assert.throws(() => grade(task, {...probe, subRewards: {...probe.subRewards, raw_ms: 1200}}));
  });
}

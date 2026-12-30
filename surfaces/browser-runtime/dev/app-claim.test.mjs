import {test} from 'node:test';
import assert from 'node:assert/strict';
import {appClaim} from '../web/js/app-claim.js';
const good = {app_id:'com.softmax.athena.desktop',display_name:'Athena',device_id:'local-1',device_name:'Computer',version:'1'};
test('bounded first-party app claims, optional version, no unknown context', () => {
  assert.deepEqual(appClaim(good), good);
  const {version, ...minimal} = good;
  assert.deepEqual(appClaim(minimal), minimal);
  for (const patch of [{title:'private'}, {device_id:''}, {app_id:'x'.repeat(129)}, {device_name:'é'.repeat(33)}, {version:' 1'}, {display_name:'Athena\n'}, {device_id:'a/b'}]) assert.throws(() => appClaim({...good,...patch}));
});

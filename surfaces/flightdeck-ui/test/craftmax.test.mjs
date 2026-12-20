import {test} from 'node:test';
import assert from 'node:assert/strict';
import {fromCraftMax} from '../craftmax.mjs';

test('existing sidecar projection maps without product imports or fabricated success', () => {
  const overview = {
    coglets: [{name:'fast',health:'healthy'}], chat:[{id:'c1',role:'user',text:'Full request'}],
    tasks:[{id:'w',status:'failed'},{id:'f',loop:{worker:'factory'},status:'done'}],
    native:{slow_loop:{active_goal:{title:'Goal',status:'failed'},prompt_xray:{layers:[{id:'L1',content:'Policy'}]}}},
    memory:{timeline:{entries:[{id:'t'}]},'memory/updates':[{id:'u'}]},
    recent_events:[{data:{publisher:'fast',event:{to:'slow',payload:{text:'request'}}}}],
  };
  const result = fromCraftMax(overview,{scope:'owner/helper/session'});
  assert.deepEqual(result.edges,[{from:'fast',to:'slow'}]);
  assert.equal(result.work.length,2); assert.equal(result.work[0].status,'failed');
  assert.deepEqual(result.factory,[overview.tasks[1]]);
  assert.deepEqual(result.memory.timeline,[{id:'t'}]); assert.deepEqual(result.memory.updates,[{id:'u'}]);
  assert.equal(result.messages[0].text,'Full request');
  assert.equal(result.fast.layers[0].available,false);
  assert.throws(() => fromCraftMax(overview), /scope/);
});

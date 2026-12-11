from pathlib import Path
import sqlite3,json
r=Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures/cc96-r12')
p=r/'hub_state/kernel.db';print('DB_STAT',p.stat());c=sqlite3.connect(str(p));c.execute('pragma query_only=on');c.row_factory=sqlite3.Row
print('LOCAL_ITEMS',[dict(x) for x in c.execute('select role,request,state,attempted,deadline,local_deadline,terminal from work_router_items')])
for x in c.execute('select id,accepted,receipt,envelope from work_adapter_actions'):
 d=dict(x);e=json.loads(d.pop('envelope'));print('ADAPTER_ACTION',d,'ENVELOPE_DEADLINE',e.get('deadline'),'ARGS_DEADLINE',e.get('args',{}).get('deadline'))
print('CLOCK_CONFIG',json.dumps(json.loads((r/'helper/work_hub_config.json').read_text()),indent=2))

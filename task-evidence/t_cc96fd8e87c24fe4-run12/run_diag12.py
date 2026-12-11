from pathlib import Path
import subprocess,os,json,time
base=Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures/t_cc96fd8e87c24fe4'); r=base.parent/'cc96-r12'
helper=base/'diag11/repo/target/debug/softmax-runtime'
assert helper.exists()
assert not (r/'runtime.wal').exists(), 'authorized first entry only'
assert (r/'surface/ledger.cbor').read_bytes()==b'\xa0'
s=base/'source/apps/softmax-mac/proofs/daily-loop/Sources/DailyLoopProof/Proof.swift'
h=base/'source/apps/softmax-mac/Runtime/Sources/SoftmaxRuntime/RuntimeHost.swift'
orig=s.read_text(); ho=h.read_text(); assert 'DIAG' not in orig
new=orig.replace('import SoftmaxRuntime','@testable import SoftmaxRuntime')
new=new.replace('guard started, await wait(8, { session != nil }), let current = session else {', 'fputs("DIAG12 speech.start accepted=\\(started) state=\\(host.state) error=\\(host.errorMessage ?? \"none\")\\n", stderr)\n            guard started, await wait(8, { session != nil }), let current = session else {\n                fputs("DIAG12 wait state=\\(host.state) error=\\(host.errorMessage ?? \"none\")\\n", stderr)')
new=new.replace('await host.stop(); host.onAction = nil', 'for row in await host.diagnosticsForTesting() { fputs("TRACE12 " + row + "\\n", stderr) }; await host.stop(); host.onAction = nil')
needle='tracePump("frame-meta12 kind=\\(String(describing: body?["kind"])) seq=\\(String(describing: body?["seq"])) time=\\(String(describing: body?["logical_time"]))")'
old='tracePump(prefix + " " + (value["type"]?.hostText ?? "?") + " id=" + id + " accepted=" + accepted)'
assert ho.count(old)==1
hn=ho.replace(old,old+'\n        '+needle)
positions={p:p.stat().st_size for p in (r/'logs').glob('*.log')}
s.write_text(new); h.write_text(hn)
try:
 package=s.parents[2]
 subprocess.run(['xcrun','swift','build','--package-path',str(package),'-Xswiftc','-DCOGLET_RUNTIME_TEST_HOOKS'],check=True)
 env=os.environ.copy(); env.update(COGLET_RUNTIME_HELPER=str(helper),COGLET_HUB_HELPER='/Users/daveey/coglet-delivery-t_b7ee7397d5b64ee8/Softmax.app/Contents/Helpers/coglet-hub')
 out=subprocess.run([str(package/'.build/debug/DailyLoopProof'),str(r),'--acknowledge-live-write'],env=env,capture_output=True,text=True,timeout=100)
 print('DIAGNOSTIC_ONLY_RC22_SOURCE',out.returncode,out.stdout,out.stderr)
finally:
 s.write_text(orig); h.write_text(ho)
 for p in sorted((r/'logs').glob('*.log')):
  with p.open('r',errors='replace') as f:
   f.seek(positions.get(p,0)); data=f.read()
  print('NEW_LOG12',p.name,data[-10000:])

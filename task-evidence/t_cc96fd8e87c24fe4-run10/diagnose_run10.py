from pathlib import Path
import json,subprocess,os
base=Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures/t_cc96fd8e87c24fe4')
r=base.parent/'cc96-r9'
for f in ['helper/work_hub_config.json','work_router.json']:
 d=json.loads((r/f).read_text()); print(f, json.dumps(d)[:14000])
s=base/'source/apps/softmax-mac/proofs/daily-loop/Sources/DailyLoopProof/Proof.swift'
orig=s.read_text()
assert 'DIAG' not in orig
new=orig.replace('guard started, await wait(8, { session != nil }), let current = session else {', 'fputs("DIAG speech.start accepted=\\(started) state=\\(host.state) error=\\(host.errorMessage ?? \"none\")\\n", stderr)\n            guard started, await wait(8, { session != nil }), let current = session else {\n                fputs("DIAG wait state=\\(host.state) error=\\(host.errorMessage ?? \"none\")\\n", stderr)')
new=new.replace('guard submitted, await wait(35, { results[call] != nil }), let action = results[call] else {', 'fputs("DIAG tool accepted=\\(submitted) state=\\(host.state) error=\\(host.errorMessage ?? \"none\")\\n", stderr)\n            guard submitted, await wait(35, { results[call] != nil }), let action = results[call] else {\n                fputs("DIAG toolwait state=\\(host.state) error=\\(host.errorMessage ?? \"none\")\\n", stderr)')
new=new.replace('let passed = resultMatches(action.arguments, expected: expected)', 'fputs("DIAG result status=\\(text(action.arguments[\"status\"]) ?? \"none\") value-status=\\(text(action.arguments[\"value\"]?[\"status\"]) ?? \"none\") summary-present=\\(text(action.arguments[\"value\"]?[\"summary\"]) != nil)\\n", stderr)\n            let passed = resultMatches(action.arguments, expected: expected)')
new=new.replace('await host.stop(); host.onAction = nil', 'for row in await host.diagnosticsForTesting() { fputs("TRACE " + row + "\\n", stderr) }; await host.stop(); host.onAction = nil')
new=new.replace('host.installScreenSurface(UnavailableOwner("screen."))','host.automaticallyPolls = false\n        host.installScreenSurface(UnavailableOwner("screen."))')
new=new.replace('import SoftmaxRuntime','@testable import SoftmaxRuntime')
h=base/'source/apps/softmax-mac/Runtime/Sources/SoftmaxRuntime/RuntimeHost.swift'
ho=h.read_text()
needle='tracePump(prefix + " " + (value["type"]?.hostText ?? "?") + " id=" + id + " accepted=" + accepted)'
assert needle in ho
hn=ho.replace(needle, needle + '\n        tracePump("frame-meta kind=\\(String(describing: body?["kind"])) seq=\\(String(describing: body?["seq"])) time=\\(String(describing: body?["logical_time"]))")')
hn=hn.replace(needle, needle + '\n        if ["capabilities", "grants"].contains(value["type"]?.hostText ?? "") { tracePump("CONTROL-HEX " + bytes.map { String(format: "%02x", $0) }.joined()) }')
hn=hn.replace('["capabilities", "grants"].contains', '["capabilities", "grants", "accept", "event"].contains')
import tarfile
with tarfile.open(base/'run10-before.tar', 'w') as archive:
 for name in ['runtime.json','runtime.wal','binding.json']:
  archive.add(r/name,arcname=name)
s.write_text(new)
h.write_text(hn)
try:
 package=s.parents[2]
 subprocess.run(['xcrun','swift','build','--package-path',str(package),'-Xswiftc','-DCOGLET_RUNTIME_TEST_HOOKS'],check=True)
 env=os.environ.copy(); helpers='/Users/daveey/coglet-delivery-t_b7ee7397d5b64ee8/Softmax.app/Contents/Helpers/'
 env.update(COGLET_RUNTIME_HELPER=helpers+'cogletd',COGLET_HUB_HELPER=helpers+'coglet-hub')
 out=subprocess.run([str(package/'.build/debug/DailyLoopProof'),str(r),'--acknowledge-live-write'],env=env,capture_output=True,text=True,timeout=80)
 print('DIAGNOSTIC',out.returncode,out.stdout,out.stderr[-14000:])
finally:
 s.write_text(orig)
 h.write_text(ho)
 for p in sorted((r/'logs').glob('*.log')):
  print('LOG',p.name,p.read_text(errors='replace')[-6000:])

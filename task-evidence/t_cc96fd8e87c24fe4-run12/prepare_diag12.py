from pathlib import Path
import subprocess,os
base=Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures/t_cc96fd8e87c24fe4/diag11')
repo=base/'repo'
p=repo/'crates/coglet-runtime/src/native_engine.rs';s=p.read_text()
s='\n'.join(line for line in s.split('\n') if 'eprintln!("NATIVE_ENGINE12' not in line and 'eprintln!("NATIVE_EXECUTION12' not in line)
a='        let failure = outcome.result.err().map(engine_failure);'
b='''        eprintln!("NATIVE_ENGINE12 ok={} compute={} host_bytes={} error={:?}", outcome.result.is_ok(), outcome.compute_used, outcome.host_bytes_used, outcome.result.as_ref().err());
'''+a
assert s.count(a)==1;s=s.replace(a,b)
a='            let mut locked = service.lock().map_err(|_| "runtime service poisoned")?;\n            engine.work_cutoff = None;'
b='''            eprintln!("NATIVE_EXECUTION12 ok={} error={:?}", result.is_ok(), result.as_ref().err());
'''+a
assert s.count(a)==1;s=s.replace(a,b);p.write_text(s)
p=repo/'crates/coglet-runtime/src/surface.rs';s=p.read_text()
a='NATIVE_REJECTION11';assert a in s or 'NATIVE_REJECTION12' in s;s=s.replace(a,'NATIVE_REJECTION12');p.write_text(s)
env=os.environ.copy();env.update(RUSTUP_HOME=str(base/'rust'),CARGO_HOME=str(base/'cargo'),PATH=str(base/'cargo/bin')+':/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin',CARGO_BUILD_JOBS='4')
subprocess.run([str(base/'cargo/bin/cargo'),'build','--locked','-p','coglet-runtime','--bin','softmax-runtime','--no-default-features','--features','native-engine'],cwd=repo,env=env,check=True)
print('DIAGNOSTICS12_READY',flush=True)

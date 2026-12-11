from pathlib import Path
import os, subprocess, urllib.request, hashlib, shutil
base=Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures/t_cc96fd8e87c24fe4')
diag=base/'diag11'
diag.mkdir(exist_ok=True)
assert shutil.disk_usage(base).free > 8*1024**3
rust=diag/'rust'; cargo=diag/'cargo'
env=os.environ.copy(); env.update(RUSTUP_HOME=str(rust), CARGO_HOME=str(cargo))
url='https://static.rust-lang.org/rustup/dist/aarch64-apple-darwin/rustup-init'
installer=diag/'rustup-init'
if not (cargo/'bin/cargo').exists():
 data=urllib.request.urlopen(url,timeout=60).read()
 expected=urllib.request.urlopen(url+'.sha256',timeout=30).read().decode().split()[0]
 assert hashlib.sha256(data).hexdigest()==expected
 installer.write_bytes(data); installer.chmod(0o700)
 subprocess.run([str(installer),'-y','--no-modify-path','--profile','minimal','--default-host','aarch64-apple-darwin','--default-toolchain','1.97.1'],env=env,check=True)
env['PATH']=str(cargo/'bin')+':/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin'
env['CARGO_BUILD_JOBS']='4'
repo=diag/'repo'
assert (repo/'Cargo.toml').exists()
p=repo/'crates/coglet-runtime/src/surface.rs'
s=p.read_text()
needle='''            self.disconnect();
            return -2;
        }
        0
    }
    fn receive'''
assert s.count(needle)==1
if 'NATIVE_REJECTION11' not in s:
 p.write_text(s.replace(needle,'''            eprintln!("NATIVE_REJECTION11 now={now} error={error}");
'''+needle))
subprocess.run([str(cargo/'bin/cargo'),'build','--locked','-p','coglet-runtime','--bin','softmax-runtime','--no-default-features','--features','native-engine'],cwd=repo,env=env,check=True)
print('PRIVATE_NATIVE_DIAGNOSTIC_BUILT',repo/'target/debug/softmax-runtime',flush=True)

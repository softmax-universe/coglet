from pathlib import Path
import subprocess,os,shutil
base=Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures/t_cc96fd8e87c24fe4'); diag=base/'diag11'; repo=diag/'repo'
shutil.copyfile(diag/'fresh_probe11.rs',repo/'crates/coglet-runtime/src/bin/fresh_probe11.rs')
p=repo/'crates/coglet-runtime/Cargo.toml'; text=p.read_text()
if 'name = "fresh-probe11"' not in text:
 p.write_text(text+'\n[[bin]]\nname = "fresh-probe11"\npath = "src/bin/fresh_probe11.rs"\nrequired-features = ["native-engine"]\n')
env=os.environ.copy(); env.update(RUSTUP_HOME=str(diag/'rust'),CARGO_HOME=str(diag/'cargo'),PATH=str(diag/'cargo/bin')+':/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin',CARGO_BUILD_JOBS='4')
subprocess.run([str(diag/'cargo/bin/cargo'),'run','--locked','-p','coglet-runtime','--bin','fresh-probe11','--no-default-features','--features','native-engine','--',str(diag/'all10.json'),str(base.parent/'cc96-r9'),str(diag/'fresh-probe2.wal')],cwd=repo,env=env,check=True)

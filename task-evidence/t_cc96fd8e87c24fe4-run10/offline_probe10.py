from pathlib import Path
import re,json,subprocess
root=Path('/home/ubuntu/t_cc96fd8e87c24fe4')
p=root/'repo/crates/coglet-runtime/src/surface.rs'
original=p.read_text()
needle='''            self.disconnect();
            return -2;
        }
        0
    }
    fn receive'''
assert original.count(needle)==1
p.write_text(original.replace(needle,'''            eprintln!("OFFLINE_FIRST_REJECTION {error}");
'''+needle))
a=re.findall(r'CONTROL-HEX ([a-f0-9]+)',(root/'run10-all.txt').read_text())
(root/'all10.json').write_text(json.dumps(a))
print('EXACT_SENT_FRAME_COUNT',len(a))
try:
 subprocess.run(['cargo','run','-p','coglet-runtime','--example','probe_native','--no-default-features','--features','native-engine','--',str(root/'all10.json'),str(root/'offline10')],cwd=root/'repo',check=True)
finally: p.write_text(original)

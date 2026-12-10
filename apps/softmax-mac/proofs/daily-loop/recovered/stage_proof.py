import pathlib,subprocess,shutil,plistlib,hashlib
r=pathlib.Path.home()/'Library/Caches/hermes-coglet-fixtures/t_c40d19f98d954077-run16'
p=r/'proof-run17';app=p/'SteelProof.app';(app/'Contents/MacOS').mkdir(parents=True);(app/'Contents/Helpers').mkdir()
shutil.copyfile(p/'.build/debug/Proof',app/'Contents/MacOS/Proof');(app/'Contents/MacOS/Proof').chmod(0o755)
for n in ['cogletd','coglet-hub']:
 src=r/'mount/Softmax.app/Contents/Helpers'/n
 subprocess.run(['codesign','--verify','--strict','--verbose=2',str(src)],check=True)
 shutil.copyfile(src,app/'Contents/Helpers'/n);(app/'Contents/Helpers'/n).chmod(0o755)
 print('SIGNED_HELPER',n,hashlib.sha256(src.read_bytes()).hexdigest())
(app/'Contents/Info.plist').write_bytes(plistlib.dumps({'CFBundleExecutable':'Proof','CFBundleIdentifier':'com.softmax.acceptance.silent','CFBundlePackageType':'APPL','CFBundleName':'SteelProof'}))
remote='daveey@100.71.178.19'
opts=['-o','BatchMode=yes','-o','ConnectTimeout=10','-o','IdentitiesOnly=yes','-i',str(pathlib.Path.home()/'.ssh/id_ed25519')]
dest='Library/Caches/hermes-coglet-fixtures/t_c40d19f98d954077-run17'
subprocess.run(['ssh']+opts+[remote,'mkdir -m 700 -p '+dest],check=True)
subprocess.run(['scp']+opts+['-r',str(app),remote+':'+dest+'/'],check=True)
print('TRANSFERRED',dest+'/SteelProof.app')

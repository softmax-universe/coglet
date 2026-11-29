import pathlib, subprocess, hashlib, json
root=pathlib.Path(__file__).parent
repo='/home/ubuntu/.hermes/kanban/workspaces/t_01a2104f04bd501f/repo'
sha=subprocess.check_output(['git','rev-parse','67df248'],cwd=repo,text=True).strip()
manifest={}
for f in ['modules.rs','metadata.rs','strict.rs','tree.rs']:
    b=subprocess.check_output(['git','show',sha+':crates/coglet-proto/src/validator/'+f],cwd=repo)
    (root/f).write_bytes(b)
    manifest[f]=hashlib.sha256(b).hexdigest()
(root/'manifest.json').write_text(json.dumps({'head':sha,'files':manifest},indent=2))
print(sha,manifest)

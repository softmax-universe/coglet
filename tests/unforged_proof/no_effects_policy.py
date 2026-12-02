"""Bind independently audited replay source bytes; not operator boolean approval.

The committed manifest is the last independently audited BASELINE. Ordinary main
PRs never renew it: selected-source churn is audited only when a stage2 or
scheduled qualification run executes. Such a run either matches the baseline
exactly, or supplies an operator-held delta audit (kept as qualification
evidence/attachments, not a trailing commit) whose independent approval binds the
exact source commit, baseline digest, complete current selected digest and the
complete computed changed/added/removed delta. Any unreviewed byte still refuses;
the file selection is unchanged. The source audit complements (does not replace)
graph, binary and hosted controls.
"""
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'crates/coglet-gate/python'))
from guarded_transport import strict_json
MANIFEST=Path(__file__).parent/'no-effects-source-pins.json'
ROOTS=('tests/unforged_proof/driver/','tools/visualizer/native/',
       'crates/coglet-runtime/','crates/coglet-engine/','crates/coglet-engine-wamr/',
       'crates/coglet-db/','crates/coglet-fs/','crates/coglet-types/','crates/coglet-types-hub0/')
AUDIT_KEYS={'version','source','base_manifest_sha256','selected_sha256','changed','added','removed','reviewer','verdict'}
HEX64='[0-9a-f]{64}'

def selected_sources():
    raw=subprocess.check_output(['git','ls-files','-z'],cwd=ROOT)
    paths=[p.decode() for p in raw.split(b'\0') if p]
    return {p:(ROOT/p).read_bytes() for p in paths if
            p in ('Cargo.toml','.cargo/config.toml','rust-toolchain.toml') or
            (p.startswith(ROOTS) and
             (p.endswith(('.rs','.c','.h','.def','.toml','.lock')) or p.endswith('CMakeLists.txt')))}

def _pins(pins):
    if not isinstance(pins,dict) or not pins:raise ValueError('source audit pins required')
    for p,v in pins.items():
        if not isinstance(p,str) or not isinstance(v,str) or not re.fullmatch(HEX64,v):
            raise ValueError('source audit pin invalid: '+str(p))
    return pins

def verify_files(files,pins):
    _pins(pins)
    if set(files)!=set(pins):raise ValueError('source audit file set differs')
    for p,raw in files.items():
        if hashlib.sha256(raw).hexdigest()!=pins[p]:raise ValueError('source audit bytes differ: '+p)
    return dict(pins)

def compute_pins(files):
    return {p:hashlib.sha256(raw).hexdigest() for p,raw in sorted(files.items())}

def selected_digest(pins):
    return hashlib.sha256(json.dumps(pins,sort_keys=True,separators=(',',':')).encode()).hexdigest()

def delta(current,base):
    return dict(changed={p:h for p,h in current.items() if p in base and base[p]!=h},
                added={p:h for p,h in current.items() if p not in base},
                removed=sorted(p for p in base if p not in current))

def load_baseline(base_raw):
    base=strict_json(base_raw)
    if set(base)!={'version','files'} or base['version']!=1:raise ValueError('source audit schema differs')
    _pins(base['files'])
    return base['files']

def verify_delta_audit(files,base_raw,audit,source):
    """Accept current bytes only under an approved audit of the EXACT computed delta."""
    base=load_baseline(base_raw)
    if not isinstance(audit,dict) or set(audit)!=AUDIT_KEYS or audit['version']!=1:
        raise ValueError('source audit delta schema differs')
    if not isinstance(source,str) or not re.fullmatch('[0-9a-f]{40}',source) or audit['source']!=source:
        raise ValueError('source audit delta is for a different source')
    if audit['base_manifest_sha256']!=hashlib.sha256(base_raw).hexdigest():
        raise ValueError('source audit delta is for a different baseline')
    if audit['verdict']!='approve' or not isinstance(audit['reviewer'],str) or not audit['reviewer'].strip():
        raise ValueError('source audit delta lacks independent approval')
    if not isinstance(audit['changed'],dict) or not isinstance(audit['added'],dict) or not isinstance(audit['removed'],list):
        raise ValueError('source audit delta schema differs')
    current=compute_pins(files);want=delta(current,base)
    if not any(want.values()):raise ValueError('source audit delta unnecessary; baseline matches')
    if len(set(audit['removed']))!=len(audit['removed']) or \
       dict(changed=audit['changed'],added=audit['added'],removed=sorted(audit['removed']))!=want:
        raise ValueError('source audit delta differs from computed delta')
    if audit['selected_sha256']!=selected_digest(current):raise ValueError('source audit selected digest differs')
    return current

def check(audit=None,source=None):
    base_raw=MANIFEST.read_bytes()
    if audit is not None:return verify_delta_audit(selected_sources(),base_raw,audit,source)
    return verify_files(selected_sources(),load_baseline(base_raw))

def main():
    """Print the computed delta TEMPLATE for an independent reviewer; never approves."""
    import argparse
    p=argparse.ArgumentParser(description=main.__doc__);p.add_argument('--source',required=True)
    a=p.parse_args();base_raw=MANIFEST.read_bytes();current=compute_pins(selected_sources())
    print(json.dumps(dict(version=1,source=a.source,base_manifest_sha256=hashlib.sha256(base_raw).hexdigest(),
        selected_sha256=selected_digest(current),**delta(current,load_baseline(base_raw)),
        reviewer='',verdict='pending'),indent=2))

if __name__=='__main__':main()

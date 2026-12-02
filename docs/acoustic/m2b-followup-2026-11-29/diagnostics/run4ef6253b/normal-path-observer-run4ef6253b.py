#!/usr/bin/env python3
"""Two SOUNDLESS normal-path cycles. Requires a separately verified signed bundle.

Copy next to the workspace artifacts or invoke with explicit --workspace and --app.
No volume/default/consent writes. No experiment environment flag.
"""
import argparse
import ctypes as c
import datetime
import json
import os
from pathlib import Path
import subprocess
import signal
import time

parser = argparse.ArgumentParser()
parser.add_argument('--workspace', type=Path, required=True)
parser.add_argument('--app', type=Path, required=True)
parser.add_argument('--output', type=Path, required=True)
a = parser.parse_args()
assert a.app.is_dir(), 'signed app absent; do not launch an older substitute'
assert a.app.resolve().is_relative_to(a.workspace.resolve())
assert a.output.resolve().is_relative_to(a.workspace.resolve())
a.output.mkdir(exist_ok=False)
ca = c.CDLL('/System/Library/Frameworks/CoreAudio.framework/CoreAudio')
cf = c.CDLL('/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation')
cf.CFStringGetCString.argtypes = [c.c_void_p, c.c_char_p, c.c_long, c.c_uint32]
cf.CFRelease.argtypes = [c.c_void_p]

class Address(c.Structure):
    _fields_ = [('selector', c.c_uint32), ('scope', c.c_uint32), ('element', c.c_uint32)]

def cc(s):
    return int.from_bytes(s.encode(), 'big')

def one(dev, sel, scope='glob'):
    prop = Address(cc(sel), cc(scope), 0)
    value, size = c.c_uint32(), c.c_uint32(4)
    rc = ca.AudioObjectGetPropertyData(dev, c.byref(prop), 0, None, c.byref(size), c.byref(value))
    return [rc, value.value if rc == 0 and size.value == 4 else None]

def array(dev, sel, scope='glob'):
    prop = Address(cc(sel), cc(scope), 0)
    size = c.c_uint32()
    rc = ca.AudioObjectGetPropertyDataSize(dev, c.byref(prop), 0, None, c.byref(size))
    if rc or size.value % 4:
        return [rc, []]
    value = (c.c_uint32 * (size.value // 4))()
    rc = ca.AudioObjectGetPropertyData(dev, c.byref(prop), 0, None, c.byref(size), value)
    return [rc, list(value) if rc == 0 else []]

def string(dev, sel):
    prop = Address(cc(sel), cc('glob'), 0)
    value = c.c_void_p()
    size = c.c_uint32(c.sizeof(value))
    rc = ca.AudioObjectGetPropertyData(dev, c.byref(prop), 0, None, c.byref(size), c.byref(value))
    if rc or not value:
        return [rc, None]
    buf = c.create_string_buffer(4096)
    ok = cf.CFStringGetCString(value, buf, len(buf), 0x08000100)
    cf.CFRelease(value)
    return [rc, buf.value.decode() if ok else None]

def inventory():
    status, ids = array(1, 'dev#')
    assert status == 0
    return [dict(id=d, uid=string(d, 'uid '), name=string(d, 'lnam'),
                 input_streams=array(d, 'stm#', 'inpt'), output_streams=array(d, 'stm#', 'outp')) for d in ids]

def defaults():
    return dict(input=one(1, 'dIn '), output=one(1, 'dOut'), system=one(1, 'sOut'))

def volume():
    return subprocess.check_output(['osascript', '-e', 'output volume of (get volume settings)'], text=True).strip()

def save(name, value):
    (a.output / name).write_text(json.dumps(value, indent=2) + '\n')

before, before_defaults, before_volume = inventory(), defaults(), volume()
save('device-inventory-before.json', before)
save('defaults-before.json', before_defaults)
input_uid = 'AppleUSBAudioEngine:Unknown Manufacturer:Unknown USB Audio Device:9EDD88D0:3'
output_uid = '1E6DE476-0000-0000-0A1D-0104B5502278'
uid_map = {d['uid'][1]: d['id'] for d in before if d['uid'][0] == 0}
assert input_uid in uid_map and output_uid in uid_map
assert before_defaults['input'] == [0, uid_map[input_uid]]
assert subprocess.run(['pgrep', '-x', 'face-acoustic'], capture_output=True).returncode == 1
cmd = ['open', '-n', '-W', '--env', 'FACE_AUDIO_ROUTE_TRACE=1', '--env', 'FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR=0', '--stdout', str(a.output / 'stdout.txt'),
       '--stderr', str(a.output / 'stderr.txt'), str(a.app), '--args', '--diagnose-reused-host-lifecycle',
       '--cycles', '2', '--default-input-uid', input_uid, '--output-uid', output_uid, '--out', str(a.output / 'diagnostic')]
save('launch-command.json', cmd)
start = time.monotonic()
proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
with (a.output / 'process-routes.jsonl').open('w') as routes, (a.output / 'inventory-samples.jsonl').open('w') as inventories:
    while proc.poll() is None and time.monotonic() - start < 25:
        now = datetime.datetime.now(datetime.timezone.utc).isoformat()
        ids = subprocess.run(['pgrep', '-f', str(a.app / 'Contents/MacOS/face-acoustic')], capture_output=True, text=True).stdout.split()
        targets = set(map(int, ids))
        for obj in array(1, 'prs#')[1]:
            pid = one(obj, 'ppid')[1]
            if pid in targets:
                row = dict(time=now, pid=pid, process_object=obj, input_devices=array(obj, 'pdv#', 'inpt'),
                           output_devices=array(obj, 'pdv#', 'outp'), running_input=one(obj, 'piri'), running_output=one(obj, 'piro'))
                routes.write(json.dumps(row) + '\n')
                routes.flush()
        inventories.write(json.dumps(dict(time=now, inventory=inventory(), defaults=defaults())) + '\n')
        inventories.flush()
        time.sleep(.05)
    if proc.poll() is None:
        # Only our previously absent, exact-bundle executable can be stopped.
        ids = subprocess.run(['pgrep', '-f', str(a.app / 'Contents/MacOS/face-acoustic')], capture_output=True, text=True).stdout.split()
        for pid in map(int, ids):
            try:
                os.kill(pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        save('timeout.json', dict(open_pid=proc.pid, terminated_app_pids=list(map(int, ids)), elapsed=time.monotonic() - start))
        raise RuntimeError('bounded launch timeout; preserved partial evidence and terminated only exact-bundle app')
    save('open-result.json', dict(rc=proc.wait(), elapsed=time.monotonic() - start))
save('device-inventory-after.json', inventory())
save('defaults-after.json', defaults())
save('volume-before-after.json', [before_volume, volume()])
print('Recorded only two soundless cycles. Analyze physical routes and between-cycle device disappearance; open rc alone is not a pass.')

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

def pids_for_executable(executable):
    """Match OS executable paths, not regexes or unresolved bundle aliases."""
    expected = executable.resolve(strict=True)
    result = subprocess.run(['ps', '-ww', '-axo', 'pid=,comm='], capture_output=True,
                            text=True, check=True, timeout=2)
    pids = set()
    for line in result.stdout.splitlines():
        fields = line.strip().split(None, 1)
        if len(fields) != 2 or not fields[0].isdigit():
            continue
        try:
            actual = Path(fields[1]).resolve(strict=True)
        except (OSError, RuntimeError):
            continue
        if actual == expected:
            pids.add(int(fields[0]))
    return pids


def owned_pids(executable, output):
    """The fresh per-run --out suffix distinguishes this launch from another."""
    owned = set()
    for pid in pids_for_executable(executable):
        result = subprocess.run(['ps', '-ww', '-p', str(pid), '-o', 'args='],
                                capture_output=True, text=True, timeout=2)
        if result.returncode == 0 and result.stdout.rstrip().endswith(' --out ' + str(output)):
            owned.add(pid)
    return owned


def cleanup_launch(proc, executable, output):
    """Best effort, bounded; report signals separately from verified disappearance."""
    receipt = {'term_sent': [], 'remaining_owned': None, 'errors': []}
    try:
        for pid in sorted(owned_pids(executable, output)):
            # Recheck executable plus unique arguments immediately before signaling.
            if pid in owned_pids(executable, output):
                try:
                    os.kill(pid, signal.SIGTERM)
                    receipt['term_sent'].append(pid)
                except ProcessLookupError:
                    pass
        deadline = time.monotonic() + 2
        while True:
            remaining = owned_pids(executable, output)
            if not remaining or time.monotonic() >= deadline:
                receipt['remaining_owned'] = sorted(remaining)
                break
            time.sleep(.05)
    except Exception as error:
        receipt['errors'].append(repr(error))
    try:
        receipt['open_rc'] = proc.wait(timeout=2)
    except subprocess.TimeoutExpired:
        # This Popen object is our own open waiter, not an app matched by name.
        proc.terminate()
        try:
            receipt['open_rc'] = proc.wait(timeout=2)
        except subprocess.TimeoutExpired:
            receipt['errors'].append('open waiter did not exit after TERM')
    return receipt


def supervise_launch(proc, observe, cleanup, after):
    """Run cleanup and after-state receipts even when sampling raises."""
    primary_error = None
    try:
        return observe()
    except BaseException as error:
        primary_error = error
        raise
    finally:
        secondary_errors = []
        for step in (cleanup, after):
            try:
                step()
            except Exception as error:
                secondary_errors.append(repr(error))
        if secondary_errors:
            if primary_error is None:
                raise RuntimeError('Cleanup/after-state error: ' + repr(secondary_errors))
            print('Secondary cleanup/after-state errors (original failure preserved):', secondary_errors)


def validate_routes(recorded, input_id, output_id):
    active = [row for row in recorded if row['running_output'] == [0, 1]]
    if not active:
        raise RuntimeError('Observer recorded no active exact-executable physical routes; NOT verified')
    if not all(row['input_devices'] == [0, [input_id]] and
               row['output_devices'] == [0, [output_id]] for row in active):
        raise RuntimeError('Wrong physical route; preserve evidence')
    return len(active)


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
    return subprocess.check_output(['osascript', '-e', 'output volume of (get volume settings)'], text=True, timeout=2).strip()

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
executable = a.app / 'Contents/MacOS/face-acoustic'
if pids_for_executable(executable):
    raise RuntimeError('Exact executable already running; do not launch or signal it')
if subprocess.run(['pgrep', '-x', 'face-acoustic'], capture_output=True, timeout=2).returncode != 1:
    raise RuntimeError('Another acoustic harness may be running; no launch')
cmd = ['open', '-n', '-W', '--env', 'FACE_AUDIO_ROUTE_TRACE=1', '--env', 'FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR=0', '--stdout', str(a.output / 'stdout.txt'),
       '--stderr', str(a.output / 'stderr.txt'), str(a.app), '--args', '--diagnose-reused-host-lifecycle',
       '--cycles', '2', '--default-input-uid', input_uid, '--output-uid', output_uid, '--out', str(a.output / 'diagnostic')]
save('launch-command.json', cmd)
start = time.monotonic()
proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
def observe():
    with (a.output / 'process-routes.jsonl').open('w') as routes, (a.output / 'inventory-samples.jsonl').open('w') as inventories:
        while proc.poll() is None and time.monotonic() - start < 25:
            now = datetime.datetime.now(datetime.timezone.utc).isoformat()
            targets = owned_pids(executable, a.output / 'diagnostic')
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
            raise RuntimeError('bounded launch timeout; cleanup receipt will state actual outcome')
        save('open-result.json', dict(rc=proc.wait(timeout=2), elapsed=time.monotonic() - start))


cleanup_result = {}

def cleanup():
    cleanup_result.update(cleanup_launch(proc, executable, a.output / 'diagnostic'))
    save('cleanup-result.json', cleanup_result)


def after():
    errors = []
    for name, getter in [('device-inventory-after.json', inventory),
                         ('defaults-after.json', defaults),
                         ('volume-before-after.json', lambda: [before_volume, volume()])]:
        try:
            save(name, getter())
        except Exception as error:
            errors.append(dict(receipt=name, error=repr(error)))
    save('after-state-errors.json', errors)
    if errors:
        raise RuntimeError('Some after-state receipts failed; inspect after-state-errors.json')


supervise_launch(proc, observe, cleanup, after)
if cleanup_result.get('remaining_owned') != [] or cleanup_result.get('errors'):
    raise RuntimeError('Cleanup incomplete or unverified; inspect cleanup-result.json')
recorded = [json.loads(line) for line in (a.output / 'process-routes.jsonl').read_text().splitlines()]
validate_routes(recorded, uid_map[input_uid], uid_map[output_uid])
print('Recorded only two soundless cycles with active physical-route samples. Analyze per-cycle coverage and destroy receipts separately.')

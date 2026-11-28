#!/usr/bin/env python3
"""One bounded scenario runner for native and behavioral-mock app surfaces.

The existing Rust app_surface_peer is the protocol/schema-validating DRIVER,
not the surface under test. This runner is identical for either socket endpoint.
No UI, model, test-clock or implementation-specific assertion is imported here.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import time
import uuid

HERE = Path(__file__).resolve().parent


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def subset(expected, actual):
    if isinstance(expected, dict):
        return isinstance(actual, dict) and all(k in actual and subset(v, actual[k]) for k, v in expected.items())
    return type(expected) is type(actual) and expected == actual


def check_page(page, window, limit, revision, seen, cursors):
    require(page['window'] == window, 'controls window mismatch')
    current = page['revision']
    require(type(current) is int and current >= 0, 'invalid controls revision')
    require(revision is None or revision == current, 'mixed controls revisions')
    rows = page['controls']
    require(isinstance(rows, list) and len(rows) <= limit, 'page exceeds requested bound')
    for row in rows:
        key = row['id']
        require(isinstance(key, str) and key and key not in seen, 'empty or duplicate control id')
        seen.add(key)
    cursor = page['next']
    if cursor is not None:
        require(isinstance(cursor, str) and cursor and cursor not in cursors, 'empty/repeated cursor')
        require(bool(rows), 'nonterminal empty controls page')
        cursors.add(cursor)
    return current, cursor


class Peer:
    def __init__(self, executable, socket, evidence, profile='views_focus', sensitive_resource=False):
        self.evidence = evidence
        self.errors = (evidence / 'peer-stderr.txt').open('wb')
        require(profile in ('views_focus', 'controls', 'settings_safety'), 'unknown proof profile')
        require(not sensitive_resource or profile == 'settings_safety', 'invalid sensitive resource profile')
        command = [str(executable), str(socket), profile]
        if sensitive_resource:
            command.append('sensitive_resource')
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, stderr=self.errors)
        assert self.process.stdin is not None and self.process.stdout is not None
        self.input, self.output = self.process.stdin, self.process.stdout
        os.set_blocking(self.output.fileno(), False)
        self.pending, self.raw, self.frames, self.commands = bytearray(), bytearray(), [], []
        self.eof = False
        self.count = 0

    def receive(self, timeout):
        if self.eof:
            return
        readable, _, _ = select.select([self.output], [], [], max(0, timeout))
        if not readable:
            return
        data = os.read(self.output.fileno(), 65536)
        if not data:
            self.eof = True
            require(not self.pending, 'partial peer JSON at EOF')
            return
        self.raw.extend(data); self.pending.extend(data)
        require(len(self.raw) <= 1_048_576, 'peer evidence overflow')
        while b'\n' in self.pending:
            line, _, rest = self.pending.partition(b'\n')
            self.pending = bytearray(rest)
            value = json.loads(line)
            require(isinstance(value, dict), 'peer frame is not a map')
            self.frames.append(value)
            require(len(self.frames) <= 512, 'peer frame budget exceeded')

    def wait(self, predicate, seconds=8):
        deadline = time.monotonic() + seconds
        while True:
            result = predicate(self.frames)
            if result:
                return result
            require(not self.eof, 'peer EOF before expected response')
            require(time.monotonic() < deadline, 'wire response timed out')
            self.receive(min(.1, deadline - time.monotonic()))

    def send(self, command):
        require(self.process.poll() is None, 'peer exited before command')
        self.count += 1
        require(self.count <= 220, 'common scenario command budget exhausted')
        self.commands.append(command)
        self.input.write(json.dumps(command, separators=(',', ':')).encode() + b'\n')
        self.input.flush()

    def read(self, operation, args):
        identity = uuid.uuid4().hex
        self.send(dict(kind='read', operation=operation, args=args, id=identity))
        frame = self.wait(lambda fs: next((f for f in fs if f.get('type') == 'read_reply'
                            and f['body'].get('correlation_id') == identity), None))
        require(frame['body']['ok'] is True, 'read was refused')
        return frame['body']['value']

    def receipts(self, identity):
        accepts = [f['body'] for f in self.frames if f.get('type') == 'accept' and f['body'].get('id') == identity]
        outcomes = [f['body']['payload'] for f in self.frames if f.get('type') == 'event'
                    and f['body'].get('kind') == 'action.outcome' and f['body']['payload'].get('id') == identity]
        return accepts, outcomes

    def terminal(self, identity, after=0):
        return self.wait(lambda fs: next((f for f in fs[after:]
            if (f.get('type') == 'accept' and f['body'].get('id') == identity and f['body'].get('accepted') is False)
            or (f.get('type') == 'event' and f['body'].get('kind') == 'action.outcome'
                and f['body']['payload'].get('id') == identity)), None))

    def close(self):
        self.send(dict(kind='close'))
        deadline = time.monotonic() + 8
        while not self.eof:
            require(time.monotonic() < deadline, 'peer close did not drain')
            self.receive(.1)
        require(self.process.wait(timeout=1) == 0, 'peer protocol validation failed')

    def finish(self):
        try:
            if self.process.poll() is None:
                self.process.terminate()
                try:
                    self.process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    self.process.kill(); self.process.wait(timeout=2)
        finally:
            self.errors.close()
            self.input.close(); self.output.close()
            (self.evidence / 'wire.jsonl').write_bytes(self.raw)
            (self.evidence / 'commands.json').write_text(json.dumps(self.commands, indent=2) + '\n')


def run(peer, scenario):
    require(scenario['version'] == 1 and scenario['name'] in (
        'softmax_app_views_focus_common_wire', 'softmax_app_controls_common_wire'), 'unknown scenario')
    peer.wait(lambda fs: any(f.get('type') == 'grants' for f in fs))
    passed, last, last_readback = [], None, None
    for number, step in enumerate(scenario['steps']):
        kind = step['kind']
        if kind == 'state':
            for attempt in range(12):
                state = peer.read('softmax.app.state', {})
                records = [w for w in state['windows'] if w['window'] == step['window']['window']]
                require(len(records) == 1, 'missing/duplicate window record')
                if subset(step['window'], records[0]) and ('focus' not in step or subset(step['focus'], state['focus'])):
                    break
                require(attempt < 11, 'state did not settle')
                # Fresh read sampling only; never reissue effects or hide errors.
                peer.receive(.1)
        elif kind == 'act':
            last_readback = None
            identity, mark = uuid.uuid4().hex, len(peer.frames)
            peer.send(dict(kind='act', operation=step['operation'], args=step['args'], id=identity))
            terminal = peer.terminal(identity, mark)
            require(terminal.get('type') == 'event' and terminal['body']['payload']['status'] == 'succeeded', 'action failed')
            expected = step.get('event')
            if expected:
                peer.wait(lambda fs: any(f.get('type') == 'event' and f['body'].get('kind') == expected['kind']
                    and subset(expected['payload'], f['body']['payload']) for f in fs[mark:]))
            last = identity
        elif kind == 'change_control':
            def value():
                page = peer.read('softmax.app.controls', dict(window=step['window'], limit=128, after=None, revision=None))
                matches = [c for c in page['controls'] if c['id'] == step['control']]
                require(len(matches) == 1, 'control missing or duplicate')
                return matches[0]['value']
            original = value()
            target = next(v for v in step['values'] if v != original)
            mark, identity = len(peer.frames), uuid.uuid4().hex
            args = dict(window=step['window'], control=step['control'], verb=step['verb'], value=target['value'])
            peer.send(dict(kind='act', operation='softmax.app.invoke', args=args, id=identity))
            terminal = peer.terminal(identity, mark)
            require(terminal['type'] == 'event' and terminal['body']['payload']['status'] == 'succeeded', 'control invocation failed')
            peer.wait(lambda fs: any(f.get('type') == 'event' and f['body'].get('kind') == 'softmax.app.control_changed'
                and subset(dict(window=step['window'], control=step['control'], value=target), f['body']['payload']) for f in fs[mark:]))
            require(value() == target, 'committed control readback differs from event')
            changes = [f for f in peer.frames[mark:] if f.get('type') == 'event'
                and f['body'].get('kind') == 'softmax.app.control_changed'
                and f['body']['payload'].get('control') == step['control']]
            require(len(changes) == 1, 'control change publication multiplicity')
            # Restore through the same ordinary action, not a hidden test setter.
            restore = uuid.uuid4().hex
            peer.send(dict(kind='act', operation='softmax.app.invoke', args=dict(args, value=original['value']), id=restore))
            terminal = peer.terminal(restore)
            require(terminal['type'] == 'event' and terminal['body']['payload']['status'] == 'succeeded', 'control restore failed')
            require(value() == original, 'restore readback mismatch')
            last_readback = (step['window'], step['control'], original)
            last = identity
        elif kind == 'control_value':
            page = peer.read('softmax.app.controls', dict(window=step['window'], limit=128, after=None, revision=None))
            matches = [c for c in page['controls'] if c['id'] == step['control']]
            require(len(matches) == 1 and matches[0]['value'] == step['value'], 'control value readback mismatch')
        elif kind == 'controls':
            seen, cursors, after, revision = set(), set(), None, None
            for page_number in range(64):
                page = peer.read('softmax.app.controls', dict(window=step['window'], limit=step['limit'], after=after, revision=revision))
                revision, after = check_page(page, step['window'], step['limit'], revision, seen, cursors)
                if step.get('none_visible'):
                    # Hidden mounted controls remain registered (ADR-0030).
                    # Inspect every page, including retained cached native views.
                    require(all(row['visible'] is False for row in page['controls']),
                            'closed window exposes visible controls')
                if after is None:
                    break
            else:
                raise AssertionError('pagination did not terminate')
            require(page_number + 1 >= step['minimum_pages'], 'pagination not actually exercised')
            require(set(step['required']) <= seen, 'required controls absent')
        elif kind == 'retry_last_action':
            require(last is not None, 'retry without original action')
            accepts, outcomes = peer.receipts(last)
            require(len(accepts) == len(outcomes) == 1, 'original action receipt multiplicity')
            mark = len(peer.frames)
            peer.send(dict(kind='retry', id=last))
            peer.terminal(last, mark)
            peer.wait(lambda _: len(peer.receipts(last)[0]) == 2)
            replay_a, replay_o = peer.receipts(last)
            require(replay_a == accepts * 2 and replay_o == outcomes * 2, 'exact retry receipts differ')
            if last_readback:
                window, control, expected = last_readback
                page = peer.read('softmax.app.controls', dict(window=window, limit=128, after=None, revision=None))
                matches = [c for c in page['controls'] if c['id'] == control]
                require(len(matches) == 1 and matches[0]['value'] == expected, 'retry reapplied the old control value')
                require(not any(f.get('type') == 'event' and f['body'].get('kind') == 'softmax.app.control_changed'
                    and f['body']['payload'].get('control') == control for f in peer.frames[mark:]), 'retry emitted a duplicate control change')
        elif kind == 'idle_health_progress':
            mark = len(peer.frames)
            def healthy(fs):
                health = [f['body'] for f in fs[mark:] if f.get('type') == 'health']
                return len(health) >= 2 and health[-1]['clock'] > health[0]['clock']
            peer.wait(healthy)
            require(not any(f.get('type') == 'event' and f['body'].get('kind') == 'softmax.app.focus_changed'
                            for f in peer.frames[mark:]), 'unexpected focus observation while idle')
        elif kind in ('wrong_epoch', 'wrong_schema'):
            identity, mark = uuid.uuid4().hex, len(peer.frames)
            peer.send(dict(kind=kind, id=identity))
            frame = peer.terminal(identity, mark)
            require(frame['type'] == 'accept' and frame['body']['accepted'] is False, kind + ' was not refused before admission')
            code = 'permission_denied' if kind == 'wrong_epoch' else 'invalid_argument'
            require(frame['body']['error']['code'] == code, kind + ' refusal code')
        else:
            raise AssertionError('unknown scenario step ' + kind)
        passed.append(dict(step=number, kind=kind, status='passed'))
    peer.close()
    return dict(name=scenario['name'], status='passed', steps=passed, commands=peer.count)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--peer', type=Path, required=True)
    parser.add_argument('--socket', type=Path, required=True)
    parser.add_argument('--evidence', type=Path, required=True)
    parser.add_argument('--scenario', type=Path, default=HERE / 'views-focus.scenario')
    parser.add_argument('--profile', choices=('views_focus', 'controls', 'settings_safety'), default='views_focus')
    args = parser.parse_args()
    def terminated(_signal, _frame):
        raise SystemExit(143)  # run the owned peer's bounded finally cleanup
    signal.signal(signal.SIGTERM, terminated)
    args.evidence.mkdir(parents=True, exist_ok=False)
    peer = Peer(args.peer.resolve(), args.socket, args.evidence, profile=args.profile)
    try:
        scenario_bytes = args.scenario.read_bytes()
        report = run(peer, json.loads(scenario_bytes))
        report['scenario_sha256'] = hashlib.sha256(scenario_bytes).hexdigest()
        report['runner_sha256'] = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
        (args.evidence / 'result.json').write_text(json.dumps(report, indent=2) + '\n')
        print(json.dumps(report), flush=True)
    finally:
        peer.finish()


if __name__ == '__main__':
    main()

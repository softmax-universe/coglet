#!/usr/bin/env python3
"""Same language-neutral wire cases against reference and mock filesystem peers.

No Rust implementation imports. CBOR/framing comes from the existing neutral
harness; OpenSSL signs independently generated inputs. --installed adds stopped
install/live-CAS qualification. --tail adds committed logs using a synthetic local
Engine, not native Wasm, H-build or daemon death.
"""
import argparse
import asyncio
import copy
import hashlib
import json
import pathlib
import subprocess
import sys
import tempfile
import traceback

ROOT = pathlib.Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'conformance'))
import wire  # type: ignore[import-not-found]  # neutral harness, not implementation


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def object_hash(kind, raw):
    return hashlib.sha256(kind.encode() + b' ' + str(len(raw)).encode() + b'\0' + raw).digest()


def code_tree(files):
    root = {}
    for path, raw in files.items():
        node = root
        for segment in ('code/' + path).split('/')[:-1]:
            node = node.setdefault(segment, {})
        node[path.split('/')[-1]] = bytes.fromhex(raw)

    def tree(node):
        entries = []
        for name, child in node.items():
            is_dir = isinstance(child, dict)
            digest = tree(child) if is_dir else object_hash('blob', child)
            entries.append((name.encode() + (b'/' if is_dir else b''),
                            (b'40000' if is_dir else b'100644') + b' ' + name.encode() + b'\0' + digest))
        return object_hash('tree', b''.join(value for _, value in sorted(entries)))
    return tree(root).hex()


def leb(n):
    raw = bytearray()
    while n >= 128:
        raw.append((n & 127) | 128)
        n >>= 7
    return bytes(raw + bytes([n]))


def section(kind, raw):
    return bytes([kind]) + leb(len(raw)) + raw


def wasm():
    # Independently assembled valid ABI module: two signatures, one memory,
    # abi_alloc and handle return zero. Does not execute a guest.
    types = b'\x02\x60\x01\x7f\x01\x7f\x60\x05\x7f\x7f\x7e\x7e\x7e\x01\x7f'
    exports = bytearray(b'\x03')
    for name, kind, index in [('memory', 2, 0), ('abi_alloc', 0, 0), ('handle', 0, 1)]:
        exports += leb(len(name)) + name.encode() + bytes([kind, index])
    body = b'\x00\x41\x00\x0b'
    return (b'\0asm\x01\0\0\0' + section(1, types) + section(3, b'\x02\x00\x01')
            + section(5, b'\x01\x01\x01\x02') + section(7, exports)
            + section(10, b'\x02' + leb(len(body)) + body + leb(len(body)) + body))


class Inputs:
    def __init__(self, directory):
        self.directory = pathlib.Path(directory)
        self.keys = []
        self.public = []
        for seed in (2, 3):
            key = self.directory / f'key-{seed}.der'
            key.write_bytes(bytes.fromhex('302e020100300506032b657004220420') + bytes([seed])*32)
            self.keys.append(key)
            public = subprocess.run(['openssl', 'pkey', '-inform', 'DER', '-in', str(key),
                                     '-pubout', '-outform', 'DER'], check=True, capture_output=True).stdout
            assert public[:12].hex() == '302a300506032b6570032100'
            self.public.append(public[12:].hex())
        self.hub, coglet = self.public
        self.target = 'coglet:' + coglet
        module = wasm()
        record = dict(version='2.0', source_tree='aa'*32, recipe_sha256='bb'*32,
                      policy_sha256='cc'*32, transform_sha256='dd'*32,
                      original_sha256=sha(module), rewritten_sha256=sha(module))
        manifest = dict(version='1.0', id=self.target, subscriptions=[], required_capabilities=[],
                        exclusive_outputs=[], budgets=dict(compute=10000, compute_mode='fixture.interpreter',
                        memory_pages=2, wall_time_us=2000000, max_events=16, host_bytes=65536))
        self.files = {'bin/step.wasm': module.hex(), 'build/provenance.cbor': wire.encode(record).hex(),
                      'manifest.json': json.dumps(manifest, separators=(',', ':')).encode().hex(),
                      'payload': (b'X'*80000).hex()}

    def sign(self, value):
        unsigned = {k: v for k, v in value.items() if k != 'signature'}
        unsigned.update(hub=self.hub, coglet=self.target)
        path = self.directory / 'signing-input'
        path.write_bytes(b'coglet/hub/0:manage.patch\n' + wire.encode(unsigned))
        value['signature'] = subprocess.run(['openssl', 'pkeyutl', '-sign', '-rawin', '-keyform', 'DER',
                                            '-inkey', str(self.keys[0]), '-in', str(path)],
                                           check=True, capture_output=True).stdout.hex()
        assert len(value['signature']) == 128
        return value

    def patch(self, generation=5, files=None):
        files = self.files if files is None else files
        return self.sign(dict(revision=code_tree(files), generation=generation,
                              files=[dict(path=p, bytes=v) for p, v in sorted(files.items())]))

    def request(self, op, raw, **params):
        return dict(correlation_id=f'{op:02x}'*16, method='manage.patch', target=self.target,
                    params=dict(size=len(raw), sha256=sha(raw), **params),
                    context=dict(actor='hub:'+self.hub), timeout_ms=10000)


class Peer:
    def __init__(self, process):
        assert process.stdin is not None and process.stdout is not None
        self.writer = process.stdin
        self.reader = process.stdout

    async def command(self, command):
        await wire.write_frame(self.writer, wire.encode(command))
        return wire.decode(await wire.read_frame(self.reader))

    async def send(self, value, finish=False):
        assert await self.command(dict(hex=wire.encode(value).hex(), finish=finish)) == {'sent': True}

    async def send_after_possible_terminal(self, value):
        # Only for follow-up frames (credit): a receiver that already sent its
        # terminal rejection may STOP_SENDING unread input with protocol code 1.
        # The caller must still read and check that terminal frame.
        outcome = await self.command(dict(hex=wire.encode(value).hex(), finish=False))
        assert outcome in ({'sent': True}, {'sent': False, 'stopped': 1}), outcome
        return outcome['sent']

    async def read(self):
        return wire.decode(bytes.fromhex((await self.command({'read': True}))['hex']))

    async def begin(self, request, finish=False):
        assert await self.command({'open': True}) == {'opened': True}
        await self.send(request, finish)

    async def drop(self):
        assert await self.command({'eof': True}) == {'eof': True}
        assert await self.command({'drop': True}) == {'dropped': True}

    async def patch(self, request, raw):
        await self.begin(request)
        sent = 0
        allowance = 0
        while sent < len(raw):
            if sent == allowance:
                credit = await self.read()
                assert credit['correlation_id'] == request['correlation_id'], credit
                assert credit['type'] == 'credit', credit
                allowance = credit['bytes']
                assert sent < allowance <= min(len(raw), sent+65536), credit
            chunk = raw[sent:min(allowance, sent+32768)]
            await self.send(dict(type='chunk', correlation_id=request['correlation_id'], offset=sent, hex=chunk.hex()))
            sent += len(chunk)
        await self.send(dict(type='end', correlation_id=request['correlation_id']), True)
        # A receiver can have issued a final cumulative credit before seeing end.
        reply = await self.read()
        while reply.get('type') == 'credit':
            assert reply['bytes'] == len(raw), reply
            reply = await self.read()
        await self.drop()
        return reply

    async def unary(self, request):
        await self.begin(request, True)
        reply = await self.read()
        await self.drop()
        return reply


async def exercise(binary, kind, inputs, installed=False, tail=False):
    process = await asyncio.create_subprocess_exec(str(binary), kind, stdin=asyncio.subprocess.PIPE,
                                                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
    assert process.stdin is not None and process.stderr is not None
    results = []
    try:
        while True:
            line = await process.stderr.readline()
            if not line:
                raise RuntimeError(f'peer exited before ready: {await process.wait()}')
            if line == b'COGLET_CONFORMANCE_READY\n':
                break
        peer = Peer(process)
        original = inputs.patch()
        raw = wire.encode(original)
        request = inputs.request(2, raw)
        terminal = await peer.patch(request, raw)
        assert terminal['result']['state'] == 'applied', terminal
        assert terminal['result']['step'] == 0, terminal
        results.append('signed-multichunk-initial')
        retained = [(request, raw, terminal)]
        assert await peer.patch(request, raw) == terminal
        results.append('exact-original-id-retry')
        cases = json.loads(pathlib.Path(__file__).with_name('manage-preinstall-cases.json').read_text())
        assert len(cases) == 8 and len({case['name'] for case in cases}) == 8
        for op, case in enumerate(cases, 3):
            name, mutation, code = case['name'], case['mutation'], case['error']
            patch = inputs.patch(6)
            if mutation == 'replay':
                patch = original
            elif mutation == 'base':
                patch['base'] = original['revision']
            elif mutation == 'path':
                patch['files'][0]['path'] = case['value']
            elif mutation == 'revision':
                patch['revision'] = case['value']
            elif mutation == 'missing-executable':
                files = copy.deepcopy(inputs.files)
                del files['bin/step.wasm']
                patch = inputs.patch(6, files)
            else:
                raise ValueError(f'unknown mutation: {mutation}')
            inputs.sign(patch)
            data = wire.encode(patch)
            req = inputs.request(op, data)
            reply = await peer.patch(req, data)
            assert reply['result']['state'] == 'failed', (name, reply)
            assert reply['result']['error']['code'] == code, (name, reply)
            assert await peer.patch(req, data) == reply, (name, 'changed receipt')
            retained.append((req, data, reply))
            results.append(name)
        # A forged router signature has a typed transport refusal and never
        # creates a receipt; the harness still uploads the original raw bytes.
        forged = inputs.patch(6)
        forged['signature'] = '00'*64
        forged_raw = wire.encode(forged)
        forged_request = inputs.request(29, forged_raw)
        reply = await peer.patch(forged_request, forged_raw)
        assert reply['error']['code'] == 'unauthenticated', reply
        results.append('forged-router-signature')
        # Oversize is sent RAW to the actual receiver. No 64MiB allocation and no
        # client-side Session validation can masquerade as receiver rejection.
        oversize = inputs.request(30, raw)
        oversize['params']['size'] = 67108865
        await peer.begin(oversize, True)
        reply = await peer.read()
        assert reply['error']['code'] == 'resource_exhausted', reply
        await peer.drop()
        results.append('raw-oversize-before-credit')
        # Failed operations never advance the initial watermark. Confirm with a
        # real higher-generation signed replacement, then original receipt poll.
        files = copy.deepcopy(inputs.files)
        files['payload'] = '00'
        data = wire.encode(inputs.patch(6, files))
        replacement = inputs.request(31, data)
        reply = await peer.patch(replacement, data)
        assert reply['result']['state'] == 'applied', reply
        retained.append((replacement, data, reply))
        results.append('higher-generation-after-failures')
        poll: dict = dict(correlation_id='ee'*16, method='hub.receipt', target=inputs.target,
                    params=dict(operation_id=request['correlation_id']), context=request['context'],timeout_ms=10000)
        assert (await peer.unary(poll))['result'] == terminal['result']
        results.append('original-receipt-after-replacement')
        for refused in [forged_request, oversize]:
            poll['params']['operation_id'] = refused['correlation_id']
            reply = await peer.unary(poll)
            assert reply['error']['code'] == 'not_found', reply
        results.append('pre-admission-refusals-no-receipt')
        assert await peer.command({'restart': True}) == {'restarted': True}
        for original_request, original_bytes, original_reply in retained:
            poll['params']['operation_id'] = original_request['correlation_id']
            assert (await peer.unary(poll))['result'] == original_reply['result']
            assert await peer.patch(original_request, original_bytes) == original_reply
        results.extend(['original-applied-receipts-reopen', 'immutable-failed-receipts-reopen'])
        # No fresh ID may reuse the recovered generation, even with valid bytes.
        replay = wire.encode(inputs.patch(6, files))
        reply = await peer.patch(inputs.request(32, replay), replay)
        assert reply['result']['state'] == 'failed', reply
        assert reply['result']['error']['code'] == 'conflict', reply
        results.append('watermark-after-handler-sql-reopen')
        if installed:
            import manage_installed_cases
            results.extend(await manage_installed_cases.exercise(peer, inputs, wire, files, retained))
        if tail:
            import manage_tail_cases
            results.extend(await manage_tail_cases.exercise(peer, inputs))
        # Closing is an explicit test control, never a hub method.
        await wire.write_frame(process.stdin, wire.encode({'close': True}))
        process.stdin.close()
        assert await process.wait() == 0, (await process.stderr.read()).decode()
        return results
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()
        error = (await process.stderr.read()).decode()
        if error:
            print(error, file=sys.stderr)


async def run(args):
    report = {'status': 'running', 'implementations': {}}
    args.output.write_text(json.dumps(report, indent=2)+'\n')
    try:
        with tempfile.TemporaryDirectory(prefix='manage-preinstall-', dir=args.scratch) as directory:
            inputs = Inputs(directory)
            for kind in ['reference', 'mock']:
                report['active_implementation'] = kind
                args.output.write_text(json.dumps(report, indent=2)+'\n')
                cases = await asyncio.wait_for(exercise(args.binary, kind, inputs, args.installed, args.tail), 120)
                expected = (39 if args.installed else 18) + (11 if args.tail else 0)
                assert len(cases) == expected and len(set(cases)) == expected
                report['implementations'][kind] = {'passed': len(cases), 'skipped': 0, 'cases': cases}
                args.output.write_text(json.dumps(report, indent=2)+'\n')
                print(f'{kind}: {len(cases)} PASS / 0 skips', flush=True)
            assert report['implementations']['reference'] == report['implementations']['mock']
            report.pop('active_implementation', None)
            report['status'] = 'passed'
    except BaseException as error:
        report['status'] = 'failed'
        report['error'] = repr(error)
        report['traceback'] = traceback.format_exc()
        raise
    finally:
        args.output.write_text(json.dumps(report, indent=2)+'\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=pathlib.Path, default=ROOT/'target/debug/examples/manage_preinstall_peer')
    parser.add_argument('--scratch', type=pathlib.Path, required=True)
    parser.add_argument('--output', type=pathlib.Path, required=True)
    parser.add_argument('--installed', action='store_true', help='also run shared stopped-install/installed-CAS cases; not log/native qualification')
    parser.add_argument('--tail', action='store_true', help='shared committed-log/tail cases; requires --installed; synthetic Engine, not native Wasm')
    args = parser.parse_args()
    if args.tail and not args.installed:
        parser.error('--tail requires --installed')
    asyncio.run(run(args))

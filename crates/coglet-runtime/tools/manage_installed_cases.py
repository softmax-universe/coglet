"""Independent installed-state cases for both real wire peers.

Does not instantiate a guest or claim daemon process death/log qualification.
"""
import copy
import json
import pathlib
import subprocess


async def exercise(peer, inputs, wire, files, retained):
    results = []
    identity = await peer.command({'identity': True})
    assert identity['hub'] == inputs.hub and identity['target'] == inputs.target

    def request(op, method, params):
        return dict(correlation_id=f'{op:02x}'*16, method=method, target=inputs.target,
                    params=params, context=dict(actor='hub:'+inputs.hub), timeout_ms=10000)

    async def status():
        reply = await peer.unary(request(239, 'hub.status', {}))
        assert 'result' in reply, reply
        return reply['result']

    before = await status()
    assert before['live_tree'] is None and before['generation'] is None, before
    results.append('staging-not-live-status')
    statement = dict(purpose='delegation', hub=inputs.hub, device=identity['device'], coglet=inputs.target,
                     generation=9, expires=1800001000,
                     methods=['hub.install', 'hub.receipt', 'hub.status', 'manage.patch', 'manage.tail_log'])
    signing = pathlib.Path(inputs.directory)/'delegation-input'
    signing.write_bytes(b'coglet/hub/0:delegation\n'+wire.encode(statement))
    signature = subprocess.run(['openssl', 'pkeyutl', '-sign', '-rawin', '-keyform', 'DER',
                               '-inkey', str(inputs.keys[1]), '-in', str(signing)],
                              check=True, capture_output=True).stdout.hex()
    delegation = dict(statement=statement, signer=inputs.public[1], signature=signature)
    current = inputs.patch(6, files)['revision']
    install = request(40, 'hub.install', dict(initial=current, delegation=delegation))
    installed = await peer.unary(install)
    assert 'result' in installed and installed['result']['state'] == 'applied', installed
    results.append('signed-staged-install')
    assert await peer.unary(install) == installed
    results.append('install-original-id-retry')
    initial_status = await status()
    assert initial_status['state'] == 'stopped' and initial_status['live_tree'] == current and initial_status['generation'] == 6, initial_status
    results.append('installed-live-tree-generation')
    duplicate = copy.deepcopy(install)
    duplicate['correlation_id'] = '29'*16
    reply = await peer.unary(duplicate)
    assert reply['result'] == installed['result'], reply
    results.append('same-identity-install-original-receipt')
    data = wire.encode(inputs.patch(7, files))
    collision = inputs.request(40, data)
    reply = await peer.patch(collision, data)
    assert reply['error']['code'] == 'conflict', reply
    results.append('install-patch-id-collision')

    cases = json.loads(pathlib.Path(__file__).with_name('manage-installed-cases.json').read_text())
    assert len(cases) == 7 and len({c['name'] for c in cases}) == 7
    installed_retained = []
    for op, case in enumerate(cases, 50):
        patch = inputs.patch(7, files)
        patch['base'] = current
        mutation = case['mutation']
        if mutation == 'missing-base':
            del patch['base']
        elif mutation == 'stale-base':
            patch['base'] = '00'*32
        elif mutation == 'generation':
            patch['generation'] = 6
        elif mutation == 'path':
            patch['files'][0]['path'] = case['value']
        elif mutation == 'revision':
            patch['revision'] = '00'*32
        elif mutation == 'missing-code':
            patch['files'] = [dict(path='bin/step.wasm')]
        else:
            raise AssertionError(mutation)
        inputs.sign(patch)
        data = wire.encode(patch)
        req = inputs.request(op, data)
        reply = await peer.patch(req, data)
        assert reply['result']['state'] == 'failed', (case['name'], reply)
        assert reply['result']['error']['code'] == case['error'], (case['name'], reply)
        assert await peer.patch(req, data) == reply, reply
        assert await status() == initial_status
        installed_retained.append((req, data, reply))
        results.append(case['name'])

    forged = inputs.patch(7, files)
    forged['base'] = current
    forged['signature'] = '00'*64
    data = wire.encode(forged)
    reply = await peer.patch(inputs.request(60, data), data)
    assert reply['error']['code'] == 'unauthenticated', reply
    results.append('installed-forged-signature')
    over = inputs.request(61, data)
    over['params']['size'] = 67108865
    await peer.begin(over, True)
    reply = await peer.read()
    assert reply['error']['code'] == 'resource_exhausted', reply
    await peer.drop()
    results.append('installed-raw-oversize')

    changed = copy.deepcopy(files)
    changed['payload'] = '7468652d6e65772d636f6465'
    patch = inputs.patch(7, changed)
    patch['base'] = current
    # A true delta, not a replacement filesystem; retained manifest/module and
    # provenance must survive. Hash is independently derived from full candidate.
    patch['files'] = [dict(path='payload', bytes=changed['payload'])]
    inputs.sign(patch)
    data = wire.encode(patch)
    req = inputs.request(62, data)
    reply = await peer.patch(req, data)
    assert reply['result']['state'] == 'applied', reply
    installed_retained.append((req, data, reply))
    results.append('installed-delta-cas')
    final = await status()
    assert final['live_tree'] == patch['revision'] and final['generation'] == 7, final
    results.append('installed-successor-status')

    async def check_originals():
        for original_request, original_bytes, original_reply in retained+installed_retained:
            poll = request(238, 'hub.receipt', dict(operation_id=original_request['correlation_id']))
            assert (await peer.unary(poll))['result'] == original_reply['result']
            assert await peer.patch(original_request, original_bytes) == original_reply
        poll = request(238, 'hub.receipt', dict(operation_id=install['correlation_id']))
        assert (await peer.unary(poll))['result'] == installed['result']
        assert await peer.unary(install) == installed
    await check_originals()
    results.append('installed-immutable-original-receipts')
    assert await peer.command({'restart': True}) == {'restarted': True}
    assert await status() == final
    results.append('installed-live-status-original-store-reopen')
    await check_originals()
    results.append('installed-original-receipts-reopen')
    replay = copy.deepcopy(patch)
    replay['base'] = patch['revision']
    inputs.sign(replay)
    data = wire.encode(replay)
    reply = await peer.patch(inputs.request(63, data), data)
    assert reply['result']['state'] == 'failed' and reply['result']['error']['code'] == 'conflict', reply
    assert await status() == final
    results.append('installed-watermark-reopen')
    assert len(results) == 21 and len(set(results)) == 21, results
    return results

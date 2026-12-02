"""Neutral raw-wire tail cases; trusted-local synthetic committed log producer.

Reference uses Engine/StepHost through RuntimeService, NOT native Wasm. Reopen
retires the original handler/SQLite/WAL, NOT daemon death or process restart.
"""
import json
import time

NAMES = [
    'tail-empty-equality-waits-timeout',
    'tail-committed-jsonl-order-unicode-binary-split',
    'tail-partial-cursor-chunks',
    'tail-cumulative-credit',
    'tail-stream-65536-cap',
    'tail-above-highwater-invalid',
    'tail-no-credit-starvation-typed',
    'tail-original-bytes-cursor-handler-sql-wal-reopen',
    'tail-new-append-after-reopen',
    'tail-explicit-empty-export-deny',
    'tail-narrow-all-history-export-deny',
]


async def exercise(peer, inputs):
    results = []
    serial = 1000

    def request(offset, timeout_ms):
        nonlocal serial
        serial += 1
        return dict(correlation_id=f'{serial:032x}', method='manage.tail_log',
                    target=inputs.target, params=dict(from_offset=offset),
                    context=dict(actor='hub:'+inputs.hub), timeout_ms=timeout_ms)

    async def tail(offset, credit: int | None = 65536, increments=None, timeout_ms=1000):
        req = request(offset, timeout_ms)
        await peer.begin(req)  # FIN would cancel the observation.
        if credit is not None:
            await peer.send_after_possible_terminal(dict(type='credit', correlation_id=req['correlation_id'], bytes=credit))
        raw = bytearray()
        chunks = []
        while True:
            frame = await peer.read()
            assert frame['correlation_id'] == req['correlation_id'], frame
            if frame.get('type') != 'log':
                await peer.drop()
                return bytes(raw), frame, chunks
            part = bytes.fromhex(frame['hex'])
            assert frame['offset'] == offset+len(raw), frame
            assert 0 < len(part) <= 32768 and len(raw)+len(part) <= 65536, frame
            raw.extend(part)
            chunks.append(len(part))
            assert credit is not None and len(raw) <= credit
            if increments and len(raw) == credit:
                credit = increments.pop(0)
                await peer.send_after_possible_terminal(dict(type='credit', correlation_id=req['correlation_id'], bytes=credit))

    async def success(offset, expected, **kwargs):
        raw, terminal, chunks = await tail(offset, **kwargs)
        assert raw == expected, (offset, len(raw), len(expected))
        assert terminal.get('result') == {'next_offset': offset+len(expected)}, terminal
        return chunks

    async def append(ops):
        assert await peer.command({'append_logs': [dict(path=p, hex=b.hex()) for p, b in ops]}) == {'appended': True}

    start = time.monotonic()
    await success(0, b'', timeout_ms=250)
    assert time.monotonic()-start >= .15, 'equality returned without waiting'
    results.append(NAMES[0])
    uni = '/logs/日本 語/é à.log'
    big = bytes(i % 251 for i in range(40000))
    ops = [('/logs/stdout', b'out'), ('/logs/stderr', b'err'),
           (uni, 'héllo'.encode()), ('/logs/stdout', b'2'), ('/logs/binary', big)]
    await append(ops)
    offsets = {}
    entries = []
    for path, raw in ops:
        at = offsets.get(path, 0)
        for pos in range(0, len(raw), 32768):
            part = raw[pos:pos+32768]
            entries.append(dict(file_offset=at+pos, hex=part.hex(), path=path))
        offsets[path] = at+len(raw)
    expected = b''.join(json.dumps(e, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode()+b'\n' for e in entries)
    # Independently derive canonical bytes; collect two bounded operations.
    await success(0, expected[:65536])
    await success(65536, expected[65536:])
    results.append(NAMES[1])
    await success(3, expected[3:3+65536])
    results.append(NAMES[2])
    await success(0, expected[:65536], credit=7, increments=[41, 65536])
    results.append(NAMES[3])
    chunks = await success(0, expected[:65536])
    assert sum(chunks) == 65536
    results.append(NAMES[4])
    raw, terminal, _ = await tail(len(expected)+1)
    assert not raw and terminal['error']['code'] == 'invalid_argument', terminal
    results.append(NAMES[5])
    raw, terminal, _ = await tail(0, credit=None)
    assert not raw and terminal['error']['code'] == 'deadline_exceeded', terminal
    results.append(NAMES[6])
    assert await peer.command({'restart': True}) == {'restarted': True}
    await success(3, expected[3:3+65536])
    await success(65536, expected[65536:])
    results.append(NAMES[7])
    await append([('/logs/stdout', b'after')])
    suffix = json.dumps(dict(file_offset=4, hex=b'after'.hex(), path='/logs/stdout'), sort_keys=True, separators=(',', ':')).encode()+b'\n'
    await success(len(expected), suffix)
    await success(len(expected)+len(suffix), b'')
    results.append(NAMES[8])
    for paths, name in [([], NAMES[9]), (['/logs/stdout'], NAMES[10])]:
        assert await peer.command({'read_paths': paths}) == {'restarted': True}
        raw, terminal, _ = await tail(len(expected))
        assert not raw and terminal['error']['code'] == 'permission_denied', terminal
        results.append(name)
    assert await peer.command({'read_paths': ['/logs/']}) == {'restarted': True}
    await success(len(expected), suffix)
    assert results == NAMES
    return results

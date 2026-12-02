#!/usr/bin/env python3
"""Reproduce router2 tail fixtures from independently constructed JSONL bytes.

Trusted-local log appends happen in the peer; these files are only the wire
manage.tail_log schedule. Not native Wasm, daemon restart or Git fetch.
"""
from pathlib import Path
import json

ROOT = Path(__file__).resolve().parents[3]
HUB = '8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394'
TARGET = 'coglet:ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1'
FOREIGN = 'hub:353c8a7feeca38b2c4536e0bd2586fdb18d070e50e059f1d43f8bfefb97a7ce1'
ACTOR = 'hub:' + HUB
# Original scope/ticket authorities, provisioned only for manage.tail_log by the peer:
#   T66: scoped coglet actor + ticket (allowed); T77: ticket granted to the *hub* actor
#   (cannot be borrowed by the coglet actor); T88: granted then ended in the authority.
T66, T77, T88 = '66' * 16, '77' * 16, '88' * 16


def dumps(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + '\n')


def jsonl(ops):
    offsets = {}
    entries = []
    for path, raw in ops:
        at = offsets.get(path, 0)
        entries.append(dict(file_offset=at, hex=raw.hex(), path=path))
        offsets[path] = at + len(raw)
    return b''.join(
        json.dumps(e, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode() + b'\n'
        for e in entries
    )


def cid(n):
    return f'{n:02x}' * 16


def request(op, offset, actor=ACTOR, timeout_ms=2000, ticket=None):
    return dict(
        correlation_id=cid(op),
        method='manage.tail_log',
        target=TARGET,
        params=dict(from_offset=offset),
        context=dict(actor=actor, **({'ticket': ticket} if ticket else {})),
        timeout_ms=timeout_ms,
    )


def credit(op, amount):
    return dict(type='credit', correlation_id=cid(op), bytes=amount)


def match(value, within_ms=8000):
    return dict(match=value, within_ms=within_ms)


def success_steps(op, offset, expected, credits=None, actor=ACTOR, ticket=None):
    data = expected[offset:offset + 65536]
    steps = [dict(send=request(op, offset, actor=actor, ticket=ticket)), dict(send=credit(op, (credits or [65536])[0]))]
    sent = 0
    remaining = list((credits or [65536])[1:])
    credit_now = (credits or [65536])[0]
    while sent < len(data):
        take = min(32768, credit_now - sent, len(data) - sent)
        if take <= 0:
            credit_now = remaining.pop(0)
            steps.append(dict(send=credit(op, credit_now)))
            continue
        chunk = data[sent:sent + take]
        steps.append(match(dict(
            type='log',
            correlation_id=cid(op),
            offset=offset + sent,
            hex=chunk.hex(),
        )))
        sent += take
    steps.append(match(dict(
        type='reply',
        correlation_id=cid(op),
        result=dict(next_offset=offset + len(data)),
    )))
    return steps


def case(name, steps, description):
    return dict(
        name=name,
        peer_role='hub',
        fixtures=['hub2.' + name],
        description=description,
        timeout_ms=20000,
        steps=steps,
    )


def generate():
    ops = [
        ('/logs/stdout', b'out'),
        ('/logs/stderr', b'err'),
        ('/logs/日本 語/é à.log', 'héllo'.encode()),
        ('/logs/stdout', b'2'),
    ]
    expected = jsonl(ops)
    # stdout continues at offset 4 after out+2; do not re-run jsonl() from zero.
    suffix = json.dumps(
        dict(file_offset=4, hex=b'after'.hex(), path='/logs/stdout'),
        sort_keys=True,
        separators=(',', ':'),
    ).encode() + b'\n'
    dumps(ROOT / 'crates/coglet-runtime/examples/support/router2-tail-expected.json', dict(
        bytes_hex=expected.hex(),
        highwater=len(expected),
        suffix_hex=suffix.hex(),
        catch_up_highwater=len(expected) + len(suffix),
        actor=ACTOR,
        foreign_actor=FOREIGN,
        target=TARGET,
        tickets=dict(allowed=T66, other_actor=T77, ended=T88),
    ))
    denied = lambda op, **kw: [
        dict(send=request(op, 0, **kw)),
        match({'error.code': 'permission_denied', 'correlation_id': cid(op)}),
        dict(send=request(op + 64, 0, **kw)),
        dict(send=dict(type='credit', correlation_id=cid(op + 64), bytes=65536)),
        match({'error.code': 'permission_denied', 'correlation_id': cid(op + 64)}),
    ]
    files = {
        'tail-identical-jsonl': case(
            'tail-identical-jsonl',
            success_steps(17, 0, expected),
            'Independently constructed compact JSONL over real manage.tail_log; not Git fetch.',
        ),
        'tail-partial-cursor': case(
            'tail-partial-cursor',
            success_steps(18, 3, expected),
            'Resume inside the ordered stream; concatenate raw chunks.',
        ),
        'tail-catch-up': case(
            'tail-catch-up',
            success_steps(19, 0, expected) + success_steps(20, len(expected), expected + suffix),
            'New committed append continues the cursor. Peer appends between the two operations.',
        ),
        'tail-above-highwater': case(
            'tail-above-highwater',
            [
                dict(send=request(21, len(expected) + 1)),
                match({'error.code': 'invalid_argument', 'correlation_id': cid(21)}),
            ],
            'from_offset strictly above independently derived highwater is invalid_argument.',
        ),
        'tail-foreign-actor': case(
            'tail-foreign-actor',
            [
                dict(send=request(22, 0, actor=FOREIGN)),
                match({'error.code': 'permission_denied', 'correlation_id': cid(22)}),
            ],
            'Foreign hub actor is permission_denied; original bytes stay undisclosed.',
        ),
        'tail-cumulative-credit': case(
            'tail-cumulative-credit',
            success_steps(23, 0, expected, credits=[7, 41, 65536]),
            'Credits 7, 41, 65536 are cumulative relative to from_offset, not additive.',
        ),
        'tail-wal-reopen': case(
            'tail-wal-reopen',
            success_steps(24, 3, expected) + success_steps(25, 0, expected),
            'Original cursor/bytes survive handler/SQL/WAL reopen on the same encrypted link.',
        ),
        'tail-scoped-allowed': case(
            'tail-scoped-allowed',
            success_steps(26, 0, expected, actor=TARGET, ticket=T66)
            + denied(27, actor=ACTOR, ticket=T66),
            'Original coglet actor+ticket scope reads the exact JSONL; the same ticket is not a bearer token for another actor.',
        ),
        'tail-ended-ticket': case(
            'tail-ended-ticket',
            denied(28, actor=TARGET, ticket=T88) + success_steps(29, 0, expected),
            'A ticket really granted then ended is permission_denied with no log frame; unticketed hub authority still reads all bytes.',
        ),
        'tail-missing-ticket': case(
            'tail-missing-ticket',
            denied(30, actor=TARGET) + success_steps(31, 0, expected),
            'Omitting the ticket selects only absent-ticket authority (none for the coglet actor); positive control still reads all bytes.',
        ),
    }
    for name, body in files.items():
        dumps(ROOT / 'conformance/hub2' / f'{name}.json', body)


if __name__ == '__main__':
    generate()

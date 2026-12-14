"""Offline L8 speech-act envelope codec tests against the Rust golden contract."""
import unittest

from coglet_surface.codec import decode_profile, encode_profile
from coglet_surface.speech_act import (
    MAX_ENVELOPE_BYTES,
    MAX_KEY_BYTES,
    MAX_PAYLOAD_DEPTH,
    MAX_PAYLOAD_VALUES,
    MAX_TEXT_BYTES,
    Bounds,
    Envelope,
    Error,
    InvalidCbor,
    InvalidEnvelope,
    Performative,
    UnknownPerformative,
    decode,
    encode,
)

PERFORMATIVES = [
    (Performative.REQUEST, 'REQUEST'),
    (Performative.AGREE, 'AGREE'),
    (Performative.REFUSE, 'REFUSE'),
    (Performative.INFORM, 'INFORM'),
    (Performative.PROPOSE, 'PROPOSE'),
    (Performative.ACCEPT, 'ACCEPT'),
    (Performative.REJECT, 'REJECT'),
    (Performative.COUNTER_PROPOSE, 'COUNTER_PROPOSE'),
    (Performative.QUERY, 'QUERY'),
    (Performative.SUBSCRIBE, 'SUBSCRIBE'),
    (Performative.PUBLISH, 'PUBLISH'),
]


def envelope():
    return Envelope(
        Performative.REQUEST,
        'ab' * 16,
        'coglet:' + '01' * 32,
        'coglet:' + 'fe' * 32,
        {'method': 'example.call', 'args': {}},
    )


def wire(value):
    return encode_profile(value)


def record(env, **changes):
    data = {
        'performative': str(env.performative),
        'correlation_id': env.correlation_id,
        'sender': env.sender,
        'recipient': env.recipient,
        'payload': dict(env.payload),
    }
    data.update(changes)
    return data


def skip_item(raw, pos):
    head = raw[pos]
    pos += 1
    major, extra = head >> 5, head & 31
    if major == 7:
        return pos
    size = extra
    if extra >= 24:
        width = 1 << (extra - 24)
        size = int.from_bytes(raw[pos:pos + width], 'big')
        pos += width
    if major == 3:
        return pos + size
    if major in (4, 5):
        count = size * (2 if major == 5 else 1)
        for _ in range(count):
            pos = skip_item(raw, pos)
        return pos
    return pos


def map_pairs(raw):
    extra = raw[0] & 31
    pos = 1
    pairs = []
    for _ in range(extra):
        start = pos
        pos = skip_item(raw, pos)
        pos = skip_item(raw, pos)
        pairs.append(raw[start:pos])
    return pairs


class SpeechActTests(unittest.TestCase):
    def test_every_performative_round_trips_with_exact_names(self):
        for performative, name in PERFORMATIVES:
            with self.subTest(name=name):
                env = envelope()
                env.performative = performative
                raw = encode(env)
                self.assertEqual(decode_profile(raw)['performative'], name)
                self.assertEqual(decode(raw), env)
                self.assertEqual(encode(decode(raw)), raw)

    def test_canonical_golden_and_full_precision_payload(self):
        env = envelope()
        env.payload = {}
        expected = (
            'a56673656e6465727847636f676c65743a'
            + env.sender.removeprefix('coglet:').encode().hex()
            + '677061796c6f6164a069726563697069656e747847636f676c65743a'
            + env.recipient.removeprefix('coglet:').encode().hex()
            + '6c706572666f726d61746976656752455155455354'
            + '6e636f7272656c6174696f6e5f69647820'
            + '6162' * 16
        )
        self.assertEqual(encode(env).hex(), expected)
        env.payload = {
            'positive': 2**64 - 1,
            'negative': -(2**63),
            'nested': [True, False, None, {'z': 0, 'aa': 1}],
        }
        raw = encode(env)
        self.assertEqual(decode(raw), env)
        self.assertEqual(encode(decode(raw)), raw)
        self.assertEqual(encode_profile({'z': 0, 'aa': 1}).hex(), 'a2617a0062616101')

    def test_unknown_performatives_and_closed_schema_are_refused(self):
        for name in ('request', 'UNKNOWN', '', 'COUNTER-PROPOSE', 'INFORM '):
            with self.subTest(name=repr(name)):
                with self.assertRaises(UnknownPerformative):
                    decode(wire(record(envelope(), performative=name)))
        base = record(envelope())
        for field in ('performative', 'correlation_id', 'sender', 'recipient', 'payload'):
            missing = dict(base)
            missing.pop(field)
            with self.subTest(missing=field), self.assertRaises(Error):
                decode(wire(missing))
            wrong = dict(base)
            wrong[field] = 42
            with self.subTest(wrong=field), self.assertRaises(Error):
                decode(wire(wrong))
        extra = dict(base)
        extra['extra'] = None
        with self.assertRaises(InvalidEnvelope):
            decode(wire(extra))

    def test_identity_grammar_is_checked_on_both_paths(self):
        bads = ('', 'coglet:x', 'A' * 32, '0' * 33, 'hub:' + '0' * 64)
        for field in ('sender', 'recipient', 'correlation_id'):
            for bad in bads:
                with self.subTest(field=field, bad=bad):
                    env = envelope()
                    setattr(env, field, bad)
                    with self.assertRaises(InvalidEnvelope):
                        encode(env)
                    data = record(envelope())
                    data[field] = bad
                    with self.assertRaises(InvalidEnvelope):
                        decode(wire(data))

    def _check_bounds(self, env, valid):
        if valid:
            raw = encode(env)
            self.assertEqual(decode(raw), env)
        else:
            with self.assertRaises(Error):
                encode(env)
            with self.assertRaises(Error):
                decode(wire(record(env)))

    def test_text_key_value_count_and_depth_boundaries(self):
        env = envelope()
        env.payload = {'k' * MAX_KEY_BYTES: 't' * MAX_TEXT_BYTES}
        self._check_bounds(env, True)
        env.payload = {'over': 't' * (MAX_TEXT_BYTES + 1)}
        self._check_bounds(env, False)
        env.payload = {'k' * (MAX_KEY_BYTES + 1): None}
        self._check_bounds(env, False)
        env.payload = {'a': [None] * (MAX_PAYLOAD_VALUES - 2)}
        self._check_bounds(env, True)
        env.payload = {'a': [None] * (MAX_PAYLOAD_VALUES - 1)}
        self._check_bounds(env, False)
        nested = None
        for _ in range(1, MAX_PAYLOAD_DEPTH):
            nested = [nested]
        env.payload = {'a': nested}
        self._check_bounds(env, True)
        env.payload = {'a': [nested]}
        self._check_bounds(env, False)

    def test_complete_frame_size_boundary_and_encode_budget(self):
        env = envelope()
        env.payload = {str(i): 'x' * MAX_TEXT_BYTES for i in range(7)}
        env.payload['last'] = 'x' * 1000
        current = len(encode(env))
        env.payload['last'] = 'x' * (1000 + MAX_ENVELOPE_BYTES - current)
        self.assertEqual(len(encode(env)), MAX_ENVELOPE_BYTES)
        self._check_bounds(env, True)
        env.payload['last'] = env.payload['last'] + 'x'
        self._check_bounds(env, False)
        with self.assertRaises(Bounds):
            decode(bytes(MAX_ENVELOPE_BYTES + 1))
        env.payload = {'bad': 1.5}
        with self.assertRaises(InvalidEnvelope):
            encode(env)

    def test_invalid_unicode_is_invalid_envelope(self):
        env = envelope()
        for payload in (
            {'x': '\ud800'},
            {'\udfff': None},
            {'x': {'\ud800': None}},
        ):
            with self.subTest(payload=repr(payload)):
                env.payload = payload
                with self.assertRaises(InvalidEnvelope) as caught:
                    encode(env)
                self.assertIsInstance(caught.exception, Error)

    def test_oversized_identity_and_text_reject_before_utf8_copy(self):
        huge = 50_000
        env = envelope()
        env.sender = 'coglet:' + 'a' * huge
        with self.assertRaises(InvalidEnvelope):
            encode(env)
        env = envelope()
        env.payload = {'x': 'é' * huge}
        with self.assertRaises(Bounds):
            encode(env)
        env.payload = {'é' * huge: None}
        with self.assertRaises(Bounds):
            encode(env)

    def test_malformed_cbor_cannot_be_normalized_into_an_envelope(self):
        raw = encode(envelope())
        for length in range(len(raw)):
            with self.assertRaises(Error):
                decode(raw[:length])
        with self.assertRaises(InvalidCbor):
            decode(raw + b'\x00')
        nonshortest = bytes([0xb8, 5]) + raw[1:]
        with self.assertRaises(InvalidCbor):
            decode(nonshortest)
        pairs = map_pairs(raw)
        duplicate = bytes([0xa0 | (len(pairs) + 1)]) + b''.join(pairs) + pairs[0]
        reversed_map = bytes([0xa0 | len(pairs)]) + b''.join(reversed(pairs))
        variants = [duplicate, reversed_map]
        empty = envelope()
        empty.payload = {}
        empty_raw = encode(empty)
        self.assertEqual(empty_raw.count(b'\xa0'), 1)
        for inner in (
            bytes.fromhex('a1636261644101'),
            bytes.fromhex('a163626164fb3ff0000000000000'),
            bytes.fromhex('a163626164c0f6'),
        ):
            variants.append(empty_raw.replace(b'\xa0', inner, 1))
        for blob in variants:
            with self.subTest(blob=blob[:12].hex()), self.assertRaises(InvalidCbor):
                decode(blob)
        for blob in (
            bytes.fromhex('bfff'),
            bytes.fromhex('7fff'),
            bytes.fromhex('61ff'),
            bytes.fromhex('a10000'),
            bytes.fromhex('9bffffffffffffffff'),
        ):
            with self.subTest(raw=blob.hex()), self.assertRaises(InvalidCbor):
                decode(blob)


if __name__ == '__main__':
    unittest.main()

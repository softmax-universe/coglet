"""Local-only acceptance for decoding recorded host Noul results.

Fixture bytes were produced by the actual host serializer
(``coglet-llm`` ``decide::Journal::replay_bytes``), not hand-built shapes.
"""
import json
from pathlib import Path

import pytest

from coglet_surface.decision import NoulAnswer, NoulDecision, route_noul
from coglet_surface.noul_screen import ScreenFallback, ScreenProceed, ScreenSkip
from coglet_surface.recorded_noul import (
    MAX_RECORD_BYTES,
    RecordedNoul,
    decode_recorded_noul,
    screen_recorded_noul,
)

SINGLE = (b'{"answers":{"gate":{"kind":"noul","noul":870000}},'
          b'"usage":{"cost_microunits":34,"input_tokens":12}}')
BATCH = (
    '{"answers":{"gate":{"kind":"noul","noul":870000},'
    '"pick":{"choice":"a","confidence":600000,"kind":"choice",'
    '"probabilities":{"a":600000,"b":400000}},'
    '"rate":{"confidence":750000,"kind":"score",'
    '"probabilities":{"high":750000,"low":250000},"score":1},'
    '"é\\"{x":{"kind":"noul","noul":870000}},'
    '"usage":{"cost_microunits":136,"input_tokens":48}}'
).encode()


def dumps(value):
    return json.dumps(value, separators=(',', ':')).encode()


def test_host_bytes_single_and_batched_select_named_answer():
    assert decode_recorded_noul(SINGLE, 'gate') == RecordedNoul(870_000, 12, 34)
    assert decode_recorded_noul(BATCH, 'gate') == RecordedNoul(870_000, 48, 136)
    assert decode_recorded_noul(BATCH, 'é"{x') == RecordedNoul(870_000, 48, 136)


@pytest.mark.parametrize('threshold,expected', [
    (869_999, ScreenProceed(870_000)),
    (870_000, ScreenProceed(870_000)),
    (870_001, ScreenSkip(870_000)),
    (0, ScreenProceed(870_000)),
    (1_000_000, ScreenSkip(870_000)),
])
def test_inclusive_threshold_on_raw_p_true(threshold, expected):
    assert screen_recorded_noul(SINGLE, 'gate', threshold=threshold) == expected


def test_low_p_true_skips_even_though_false_is_confident():
    low = SINGLE.replace(b'870000', b'100000')
    # route_noul treats 900_000 certainty as confident-false; screening skips.
    assert route_noul(NoulAnswer(100_000), threshold=900_000) == NoulDecision(False, 900_000)
    assert screen_recorded_noul(low, 'gate', threshold=900_000) == ScreenSkip(100_000)


def test_zero_and_one_boundaries():
    for p in (0, 1_000_000):
        raw = SINGLE.replace(b'870000', str(p).encode())
        assert decode_recorded_noul(raw, 'gate').p_true == p


def test_original_bytes_and_inputs_preserved():
    raw = bytearray(BATCH)
    frozen = bytes(raw)
    assert screen_recorded_noul(bytes(raw), 'gate', threshold=0) == ScreenProceed(870_000)
    assert bytes(raw) == frozen
    # bytearray/memoryview/str are not host bytes and are refused.
    for bad in (raw, memoryview(frozen), frozen.decode(), None, 5):  # type: ignore[assignment]
        with pytest.raises(ValueError):
            decode_recorded_noul(bad, 'gate')
        assert screen_recorded_noul(bad, 'gate', threshold=0) == ScreenFallback()


def test_bytes_subclass_refused_without_calling_methods():
    calls = []

    class Active(bytes):
        def decode(self, *a, **k):
            calls.append('decode')
            raise AssertionError

        def startswith(self, *a, **k):
            calls.append('startswith')
            raise AssertionError

    assert screen_recorded_noul(Active(SINGLE), 'gate', threshold=0) == ScreenFallback()
    assert calls == []


def test_backend_failure_and_missing_are_fallback_never_proceed():
    for failure in (RuntimeError('boom'), ValueError('x'), KeyError('y')):
        result = screen_recorded_noul(failure, 'gate', threshold=0)
        assert result == ScreenFallback() and not result
    assert screen_recorded_noul(b'', 'gate', threshold=0) == ScreenFallback()


def test_explicit_failure_object_is_not_inspected():
    class Failure(Exception):
        def __getattribute__(self, name):
            raise AssertionError('must not inspect failure')

    assert screen_recorded_noul(Failure(), 'gate', threshold=0) == ScreenFallback()


@pytest.mark.parametrize('question', ['', 'x' * 257, 'ünï' * 100, None, b'gate', 1, 'a\ud800'])
def test_invalid_question_is_configuration_error(question):
    with pytest.raises(ValueError):
        screen_recorded_noul(SINGLE, question, threshold=0)
    with pytest.raises(ValueError):
        decode_recorded_noul(SINGLE, question)


@pytest.mark.parametrize('threshold', [-1, 1_000_001, True, False, 0.0, 1.0,
                                       float('nan'), float('inf'), '0', None])
def test_invalid_threshold_is_configuration_error_even_for_bad_bytes(threshold):
    with pytest.raises(ValueError):
        screen_recorded_noul(SINGLE, 'gate', threshold=threshold)
    with pytest.raises(ValueError):
        screen_recorded_noul(b'not json', 'gate', threshold=threshold)


def refused(raw, question='gate'):
    with pytest.raises(ValueError):
        decode_recorded_noul(raw, question)
    assert screen_recorded_noul(raw, question, threshold=0) == ScreenFallback()


def test_bounds_before_expensive_work():
    refused(SINGLE + b' ' * MAX_RECORD_BYTES)
    refused(b'{' + b'0' * (MAX_RECORD_BYTES + 1) + b'}')
    # Exactly at the byte limit still undergoes strict shape validation.
    padded = SINGLE[:-1] + b',"x":"' + b'a' * (MAX_RECORD_BYTES - len(SINGLE) - 7) + b'"}'
    assert len(padded) == MAX_RECORD_BYTES
    refused(padded)
    # Deep nesting and a huge digit run are refused, not evaluated.
    refused(b'{"answers":' + b'[' * 200_000 + b'}')
    refused(b'{"answers":{"gate":{"kind":"noul","noul":' + b'9' * 5000 + b'}},"usage":{}}')
    # More than 32 answers.
    many = {f'q{i}': {'kind': 'noul', 'noul': 1} for i in range(33)}
    refused(dumps({'answers': many, 'usage': {'input_tokens': 0, 'cost_microunits': 0}}), 'q0')
    # Too many objects hidden in an unknown field.
    junk = [{} for _ in range(5000)]
    refused(dumps({'answers': {'gate': {'kind': 'noul', 'noul': 1}}, 'usage': junk}))


@pytest.mark.parametrize('raw', [
    b' ' + SINGLE, SINGLE + b' ', SINGLE + b'\n', SINGLE + b'{}', SINGLE + SINGLE,
    b'\xef\xbb\xbf' + SINGLE, b'[' + SINGLE + b']', b'null', b'', b'{}', b'{',
    SINGLE.replace(b'"gate"', b'"g\xff"'),  # invalid UTF-8
    SINGLE.replace(b'"gate"', b'"g\\ud800"'),  # lone surrogate escape
])
def test_framing_and_utf8_refused(raw):
    refused(raw)


@pytest.mark.parametrize('raw', [
    # duplicate fields at root, usage, answers, answer
    b'{"answers":{"gate":{"kind":"noul","noul":1}},"answers":{},"usage":{"cost_microunits":0,"input_tokens":0}}',
    b'{"answers":{"gate":{"kind":"noul","noul":1},"gate":{"kind":"noul","noul":2}},"usage":{"cost_microunits":0,"input_tokens":0}}',
    b'{"answers":{"gate":{"kind":"noul","noul":1,"noul":1}},"usage":{"cost_microunits":0,"input_tokens":0}}',
    b'{"answers":{"gate":{"kind":"noul","noul":1}},"usage":{"cost_microunits":0,"cost_microunits":0,"input_tokens":0}}',
    # duplicate inside an unselected sibling
    b'{"answers":{"gate":{"kind":"noul","noul":1},"p":{"choice":"a","confidence":1,"kind":"choice","probabilities":{"a":1,"a":2}}},"usage":{"cost_microunits":0,"input_tokens":0}}',
])
def test_duplicate_fields_refused(raw):
    refused(raw)


def test_unknown_and_missing_fields_refused():
    ok = {'answers': {'gate': {'kind': 'noul', 'noul': 5}},
          'usage': {'input_tokens': 1, 'cost_microunits': 2}}
    assert decode_recorded_noul(dumps(ok), 'gate').p_true == 5
    cases = []
    for path in ('root', 'usage', 'answer'):
        for op in ('extra', 'drop'):
            v = json.loads(dumps(ok))
            target = {'root': v, 'usage': v['usage'], 'answer': v['answers']['gate']}[path]
            if op == 'extra':
                target['extra'] = 1
            else:
                target.pop(next(k for k in target if k not in ('answers',) or path != 'root'))
            cases.append(v)
    for v in cases:
        refused(dumps(v))
    # selected Noul with a Choice field, and kind casing/unknown.
    for answer in ({'kind': 'noul', 'noul': 1, 'confidence': 1},
                   {'kind': 'Noul', 'noul': 1}, {'kind': 'noul'},
                   {'kind': 'unknown', 'noul': 1}, {'noul': 1}, {'kind': None, 'noul': 1},
                   {'kind': [], 'noul': 1}, {'kind': {}, 'noul': 1}):
        refused(dumps({**ok, 'answers': {'gate': answer}}))


def test_wrong_kinds_and_absent_selected_question():
    refused(BATCH, 'pick')   # choice
    refused(BATCH, 'rate')   # score
    refused(BATCH, 'absent')
    refused(BATCH, 'GATE')   # case-sensitive, no normalization
    refused(dumps({'answers': {}, 'usage': {'input_tokens': 0, 'cost_microunits': 0}}))
    for wrong in (None, [], 'x', 1, True):
        refused(dumps({'answers': wrong, 'usage': {'input_tokens': 0, 'cost_microunits': 0}}))
        refused(dumps({'answers': {'gate': {'kind': 'noul', 'noul': 1}}, 'usage': wrong}))
        refused(dumps({'answers': {'gate': wrong}, 'usage': {'input_tokens': 0, 'cost_microunits': 0}}))


@pytest.mark.parametrize('value', [
    b'true', b'false', b'null', b'"1"', b'[1]', b'{}', b'1.0', b'1.5', b'1e3', b'1E3',
    b'0.0', b'-0', b'-1', b'+1', b'1000001', b'NaN', b'Infinity', b'-Infinity',
    b'18446744073709551616', b'4294967296',
])
def test_p_true_must_be_exact_in_range_integer(value):
    raw = SINGLE.replace(b'870000', value)
    refused(raw)


@pytest.mark.parametrize('field', ['input_tokens', 'cost_microunits'])
@pytest.mark.parametrize('value', [b'true', b'1.0', b'1e2', b'-1', b'null', b'"1"',
                                   b'18446744073709551616', b'NaN'])
def test_usage_must_be_u64_integers(field, value):
    base = json.loads(SINGLE)
    text = SINGLE.decode().replace(f'"{field}":{base["usage"][field]}',
                                   f'"{field}":{value.decode()}')
    refused(text.encode())
    max_u64 = text.replace(value.decode(), '18446744073709551615').encode()
    assert decode_recorded_noul(max_u64, 'gate').p_true == 870_000


def test_sibling_answers_are_validated_but_not_routed():
    ok = json.loads(BATCH)
    for path, bad in [
        (('pick', 'confidence'), 1_000_001), (('pick', 'confidence'), True),
        (('pick', 'choice'), 1), (('pick', 'choice'), ''),
        (('pick', 'probabilities'), []), (('pick', 'probabilities'), {'a': 1.5}),
        (('rate', 'score'), 255), (('rate', 'score'), -1), (('rate', 'score'), False),
        (('pick', 'extra'), 1),
    ]:
        v = json.loads(dumps(ok))
        v['answers'][path[0]][path[1]] = bad
        refused(dumps(v))
    # Selected answer's value is unaffected by sibling values that are valid.
    v = json.loads(dumps(ok))
    v['answers']['pick']['choice'] = 'zzz-not-in-probabilities'
    assert decode_recorded_noul(dumps(v), 'gate').p_true == 870_000


def test_no_partial_result_on_any_refusal():
    for raw in (SINGLE + b'x', SINGLE[:-2], BATCH.replace(b'600000', b'true', 1)):
        assert screen_recorded_noul(raw, 'gate', threshold=0) == ScreenFallback()


def test_module_is_not_reexported_and_has_no_new_wire_surface():
    import coglet_surface
    init = Path(coglet_surface.__file__).read_text()
    assert 'recorded_noul' not in init
    assert not hasattr(coglet_surface, 'screen_recorded_noul')


def test_container_and_string_bounds_precede_json_materialization(monkeypatch):
    import coglet_surface.recorded_noul as module

    def must_not_parse(*args, **kwargs):
        raise AssertionError('preflight must refuse before json.loads')

    monkeypatch.setattr(module.json, 'loads', must_not_parse)
    for raw in (b'{"x":' + b'{' * 5 + b'}' * 5 + b'}',
                b'{"x":[' + b'{},' * 100 + b'{}]}',
                b'{"x":"' + b'a' * (6 * 1024 + 1) + b'"}',
                b'{' + b'"x":{},' * 68 + b'"z":{}}'):
        refused(raw)


def test_label_limits_and_maximum_answer_count():
    for label in ('x' * 256, 'é' * 128, '\U0001f600' * 64):
        value = {'answers': {label: {'kind': 'noul', 'noul': 1}},
                 'usage': {'input_tokens': 0, 'cost_microunits': 0}}
        assert decode_recorded_noul(dumps(value), label).p_true == 1
    value['answers']['x' * 257] = {'kind': 'noul', 'noul': 1}
    refused(dumps(value), label)
    answers = {f'q{i}': {'kind': 'noul', 'noul': i} for i in range(32)}
    assert decode_recorded_noul(dumps({'answers': answers, 'usage': value['usage']}), 'q31').p_true == 31


def batched_label_record(kind, label, *, ensure_ascii=True, choice=None):
    value = json.loads(SINGLE)
    sibling = {'kind': kind, 'confidence': 600_000,
               'probabilities': {label: 600_000, 'other': 400_000}}
    if kind == 'choice':
        sibling['choice'] = label if choice is None else choice
    else:
        sibling['score'] = 0
    value['answers']['sibling'] = sibling
    return json.dumps(value, ensure_ascii=ensure_ascii, separators=(',', ':')).encode()


@pytest.mark.parametrize('size', [256, 257, 1024])
def test_batched_noul_accepts_host_choice_labels_through_1024_utf8_bytes(size):
    raw = batched_label_record('choice', 'x' * size)
    assert decode_recorded_noul(raw, 'gate') == RecordedNoul(870_000, 12, 34)
    assert screen_recorded_noul(raw, 'gate', threshold=870_000) == ScreenProceed(870_000)
    assert screen_recorded_noul(raw, 'gate', threshold=870_001) == ScreenSkip(870_000)


@pytest.mark.parametrize('size', [256, 257, 1024])
def test_batched_noul_accepts_host_score_labels_through_1024_utf8_bytes(size):
    raw = batched_label_record('score', 'x' * size)
    assert decode_recorded_noul(raw, 'gate') == RecordedNoul(870_000, 12, 34)
    assert screen_recorded_noul(raw, 'gate', threshold=870_000) == ScreenProceed(870_000)


@pytest.mark.parametrize('kind', ['choice', 'score'])
def test_option_label_1025_bytes_refuses_without_partial_result(kind):
    refused(batched_label_record(kind, 'x' * 1025))
    if kind == 'choice':
        # Independently bound the selected Choice string, not just map keys.
        refused(batched_label_record(kind, 'valid', choice='x' * 1025))


@pytest.mark.parametrize('name', ['x' * 257, 'é' * 128 + 'x'])
def test_question_names_still_refuse_above_256_bytes(name):
    value = json.loads(SINGLE)
    value['answers'][name] = {'kind': 'noul', 'noul': 1}
    refused(dumps(value))  # invalid sibling name also invalidates the record
    with pytest.raises(ValueError):
        decode_recorded_noul(SINGLE, name)
    with pytest.raises(ValueError):
        screen_recorded_noul(RuntimeError(), name, threshold=0)


@pytest.mark.parametrize('kind', ['choice', 'score'])
@pytest.mark.parametrize('ensure_ascii', [True, False])
@pytest.mark.parametrize('label', ['é' * 512, '😀' * 256, '\x00' * 1024,
                                   ('"\\{}' * 256)])
def test_escaped_and_multibyte_label_byte_boundaries(kind, ensure_ascii, label):
    assert len(label.encode('utf-8')) == 1024
    raw = batched_label_record(kind, label, ensure_ascii=ensure_ascii)
    assert decode_recorded_noul(raw, 'gate').p_true == 870_000
    refused(batched_label_record(kind, label + 'x', ensure_ascii=ensure_ascii))


def test_documented_public_example_runs():
    docs = (Path(__file__).parents[1] / 'RECORDED_NOUL.md').read_text()
    example = docs.split('```python\n', 1)[1].split('```', 1)[0]
    exec(compile(example, 'RECORDED_NOUL.md example', 'exec'), {})

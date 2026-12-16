"""Behavioral port of the Swift ReaderPerspective cases, plus Python-only refusals."""
import random
from pathlib import Path

import pytest

from coglet_surface.reader_perspective import (
    MAX_BINDINGS, MAX_ID_BYTES, MAX_INPUT_BYTES, MAX_NAME_BYTES, MAX_OUTPUT_BYTES,
    ReaderPerspectiveError, ReaderPerspectiveName as Name, render,
)

ANN = [Name('ann', 'Annie')]


def refuses(reason, text='', reader='r', names=None):
    with pytest.raises(ReaderPerspectiveError) as caught:
        render(text, reader, names)
    assert caught.value.reason == reason
    assert isinstance(caught.value, ValueError)


# (text, reader, names, expected) -- each row mirrors a Swift ReaderPerspectiveTests case.
GOLDEN = [
    ('{ann} met {bob}. {bob} thanked {ann}.', 'ann', ANN, 'You met bob. bob thanked you.'),
    ('{ann} met {bob}. {bob} thanked {ann}.', 'bob', ANN, 'Annie met you. You thanked Annie.'),
    ('{ann} {unknown} {ANN}', 'r', ANN, 'Annie unknown ANN'),
    ('{ann}', 'r', [Name('ann', 'Friend')], 'Friend'),
    ('{ann}', 'r', None, 'ann'),
    ('{r}. {r}! {r}? {r}, {r}\n{r}.  {r}\t{r}', 'r', None,
     'You. You! You? You, you\nyou.  you\tyou'),
    ('{a}{r}', 'r', [Name('a', 'Done. ')], 'Done. You'),
    ('"{ann} e\u0301 \\ {bob}"', 'ann', ANN, '"{ann} e\u0301 \\ {bob}"'),
    (r'\{ann}\"{ann}\" {ann}', 'r', ANN, r'\Annie\"Annie\" Annie'),
    (r'{ann} said "x \"{ann}\" y {ann}" then {ann}.', 'ann', ANN,
     r'You said "x \"{ann}\" y {ann}" then you.'),
    (r'{ann} "open \"{ann}\" {ann}', 'r', ANN, r'Annie "open \"{ann}\" {ann}'),
    ('{{ann}}', 'r', ANN, '{Annie}'),
    ('', 'r', None, ''),
]


@pytest.mark.parametrize('text,reader,names,expected', GOLDEN)
def test_reader_golden_parity(text, reader, names, expected):
    assert render(text, reader, names).encode() == expected.encode()


def test_reader_golden_parity_literals_and_repeat():
    for literal in ['{}', '{ann', '{a"nn}', '}', '{', '{"ann}']:
        assert render(literal, 'r', ANN) == literal
    text = '{ann} saw {bob}. {bob} said "{ann}" then {ann} left.'
    expected = render(text, 'bob', ANN)
    assert expected == 'Annie saw you. You said "{ann}" then Annie left.'
    assert all(render(text, 'bob', ANN) == expected for _ in range(100))
    # Names accepted as plain (id, name) pairs or as records, equivalently.
    assert render(text, 'bob', [('ann', 'Annie')]) == expected
    assert render(text, 'bob', (Name('ann', 'Annie'),)) == expected


def test_quotes_escapes_and_opaque_names():
    for count in range(7):
        slash = '\\' * count
        even = count % 2 == 0
        assert render(f'x {slash}"{{ann}}', 'r', ANN) == f'x {slash}"' + ('{ann}' if even else 'Annie')
        assert render(f'"x {slash}"{{ann}}', 'r', ANN) == f'"x {slash}"' + ('Annie' if even else '{ann}')
    # Replacements are never reparsed, quote-escaped or markup-escaped.
    assert render('{ann} {r}', 'r', [Name('ann', '"{r}"\\')]) == '"{r}"\\ you'
    assert render('{ann}', 'r', [Name('ann', '<b>&')]) == '<b>&'
    # An opaque quote in a replacement does not change quoting of later text.
    assert render('{ann} {ann}', 'r', [Name('ann', '"')]) == '" "'
    assert render('{a}{b}', 'r', [Name('a', '{b}'), Name('b', 'B')]) == '{b}B'
    # A replacement backslash does not escape the following literal quote.
    assert render('{a}"{b}"', 'r', [Name('a', '\\'), Name('b', 'B')]) == '\\"{b}"'


def test_utf8_bounds_and_duplicates():
    ident = 'é' * 64
    name = 'é' * 128
    assert (len(ident.encode()), len(name.encode())) == (MAX_ID_BYTES, MAX_NAME_BYTES)
    assert render('{' + ident + '}', ident) == 'You'
    assert render('{' + ident + '}', 'r', [Name(ident, name)]) == name
    bindings = [Name(str(n), '') for n in range(MAX_BINDINGS)]
    assert render('{0}', 'r', bindings) == ''
    text = 'é' * (MAX_INPUT_BYTES // 2)
    assert render(text, 'r') == text
    expanded = '{a}' * 256
    assert render(expanded, 'r', [Name('a', name)]) == name * 256  # exactly 65536 bytes
    assert len((name * 256).encode()) == MAX_OUTPUT_BYTES

    refuses('output_too_large', expanded + 'x', names=[Name('a', name)])
    refuses('input_too_large', text + 'x')
    refuses('too_many_bindings', names=bindings + [Name('extra', '')])
    refuses('invalid_reader', reader='')
    refuses('invalid_reader', reader=ident + 'x')
    refuses('invalid_id', names=[Name('', '')])
    refuses('invalid_id', names=[Name(ident + 'x', '')])
    refuses('name_too_large', names=[Name('a', name + 'x')])
    refuses('invalid_id', text='{' + ident + 'x}')
    # Literal text in a quoted span or malformed opener is not a reference ID.
    literal = '"{' + ident + 'x}"'
    assert render(literal, 'r') == literal
    assert render('{' + ident + 'x', 'r') == '{' + ident + 'x'
    # Bounds are bytes, not characters: 129 ASCII-wide bytes via 2-byte chars.
    refuses('invalid_id', names=[Name('é' * 64 + 'a', '')])
    refuses('input_too_large', text='é' * 8193)

    refuses('duplicate_id', names=[Name('a', 'A'), Name('a', 'B')])
    refuses('duplicate_id', names=[Name('a', 'A'), ('a', 'A')])
    # Canonically equivalent but byte-distinct spellings stay distinct.
    composed, decomposed = '\u00e9', 'e\u0301'
    pairs = [(composed, 'C'), (decomposed, 'D')]
    assert render(f'{{{composed}}} {{{decomposed}}}', 'r', pairs) == 'C D'
    assert render(f'{{{composed}}} {{{decomposed}}}', composed, pairs) == 'You D'
    assert render('{' + decomposed + '}', 'r') == decomposed
    assert Name(composed, 'C') != Name(decomposed, 'C')


def test_lone_surrogates_and_bad_types_refuse():
    refuses('invalid_text', text='a\ud800b')
    refuses('invalid_reader', reader='\udc00')
    refuses('invalid_id', names=[Name('\ud800', 'x')])
    refuses('invalid_binding', names=[Name('a', '\ud800')])
    refuses('invalid_text', text=b'bytes')
    refuses('invalid_reader', reader=None)
    refuses('invalid_reader', reader=b'r')
    refuses('invalid_binding', names={'a': 'A'})
    refuses('invalid_binding', names=['ab'])
    refuses('invalid_binding', names=[('a',)])
    refuses('invalid_binding', names=[('a', 1)])
    refuses('invalid_id', names=[(1, 'x')])
    # Valid astral (paired surrogates in UTF-8) characters are accepted byte-exactly.
    assert render('{\U0001f600} {x}', 'r', [('\U0001f600', '\U0001f601')]) == '\U0001f601 x'
    # Refusal precedence matches the Swift renderer: reader, input size, bindings.
    refuses('invalid_reader', text='x' * (MAX_INPUT_BYTES + 1), reader='')
    refuses('input_too_large', text='x' * (MAX_INPUT_BYTES + 1),
            names=[Name('', '')] * (MAX_BINDINGS + 1))
    refuses('too_many_bindings', names=[Name('', '')] * (MAX_BINDINGS + 1))
    # An exact inclusive input is fine; the 16384-byte quoted/literal case is copied.
    assert render('x' * MAX_INPUT_BYTES, 'r') == 'x' * MAX_INPUT_BYTES


def _reference(text, reader, lookup):
    """Direct, quadratic transcription of the specified scanner for differential tests."""
    data, out, i, quoted, odd = text.encode(), bytearray(), 0, False, False
    while i < len(data):
        b = data[i]
        if b == 34 and not odd:
            quoted = not quoted
        odd = (not odd) if b == 92 else False
        if b == 123 and not quoted:
            end, valid = i + 1, True
            while end < len(data) and data[end] != 125:
                valid = valid and data[end] not in (123, 34)
                end += 1
            if end < len(data) and end > i + 1 and valid:
                ref = data[i + 1:end].decode()
                if ref == reader:
                    boundary = not out or (len(out) >= 2 and out[-1] == 32 and out[-2] in b'.!?')
                    out += b'You' if boundary else b'you'
                else:
                    out += lookup.get(ref, ref).encode()
                i, odd = end + 1, False
                continue
        out.append(b)
        i += 1
    return out.decode()


def test_differential_against_direct_scanner():
    rng = random.Random(382)
    alphabet = ['{', '}', '"', '\\', 'a', 'b', 'r', ' ', '.', '!', '?', 'é', '\n']
    lookup = {'a': 'A. ', 'b': '"{r}'}
    names = [Name(k, v) for k, v in lookup.items()]
    for _ in range(3000):
        text = ''.join(rng.choice(alphabet) for _ in range(rng.randint(0, 40)))
        assert render(text, 'r', names) == _reference(text, 'r', lookup), repr(text)


def test_linear_on_many_unclosed_openers():
    # Many openers without a closer must not rescan to the end for each opener.
    text = '{a' * 8000
    assert render(text, 'r') == text


def test_readme_reader_perspective_example():
    readme = (Path(__file__).parents[1] / 'README.md').read_text()
    section = readme.split('## Caller-owned reader perspective', 1)[1].split('\n## ', 1)[0]
    code = section.split('```python\n', 1)[1].split('```', 1)[0]
    exec(compile(code, 'README.md reader perspective example', 'exec'), {})

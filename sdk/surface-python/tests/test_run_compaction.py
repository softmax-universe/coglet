"""Offline acceptance for the opt-in whole-run metadata selector."""

from copy import deepcopy
from dataclasses import FrozenInstanceError
from itertools import product
from pathlib import Path
import random
import shutil
import subprocess

import pytest

from coglet_surface.run_compaction import (
    Batch, MAX_BATCHES, MAX_ID_BYTES, U32_MAX, U64_MAX, USIZE_MAX, select_cut,
)


def batches(*groups):
    return [Batch(str(run), seq, cost) for run, costs in enumerate(groups)
            for seq, cost in enumerate(costs)]


def test_never_split_and_stop_at_first_nonfitting_run():
    data = batches([0], [1], [100], [2, 3])
    assert select_cut(data, 5, 6) == 3  # cannot skip run 2 to keep run 1
    assert select_cut(data, 5, 105) == 2
    assert select_cut(data, 5, 106) == 0
    for limit in range(1, 6):
        for budget in range(110):
            cut = select_cut(data, limit, budget)
            assert cut == 0 or data[cut - 1].run_id != data[cut].run_id
            assert cut < len(data)


def test_newest_oversized_retained_whole():
    data = batches([1], [U32_MAX, U32_MAX])
    assert select_cut(data, 99, 0) == 1
    assert select_cut(data, 99, U32_MAX) == 1
    assert select_cut(data[1:], 1, 0) == 0


@pytest.mark.parametrize('limit,budget,cut', [
    (1, 100, 3), (2, 100, 1), (3, 100, 0),
    (3, 6, 3), (3, 7, 1), (3, 8, 1), (3, 9, 0),
])
def test_exact_budget_and_run_limits(limit, budget, cut):
    assert select_cut(batches([2], [1, 2], [4]), limit, budget) == cut


def test_empty_zero_cost_and_native_domains():
    assert select_cut([], 1, 0) == 0
    assert select_cut((), USIZE_MAX, U64_MAX) == 0
    assert select_cut(batches([0], [0], [0]), 2, 0) == 1
    assert select_cut(batches([0], [0], [0]), 3, 0) == 0
    # Sequence numbers are metadata, not a monotonicity requirement.
    data = [Batch('a', U64_MAX, U32_MAX), Batch('a', 0, U32_MAX),
            Batch('b', 0, U32_MAX)]
    assert select_cut(data, USIZE_MAX, U64_MAX) == 0
    assert select_cut(data, 2, 3 * U32_MAX - 1) == 2


@pytest.mark.parametrize('field,maximum,minimum', [
    ('runs_kept', USIZE_MAX, 1), ('budget', U64_MAX, 0),
    ('seq', U64_MAX, 0), ('cost', U32_MAX, 0),
])
def test_unsigned_domains(field, maximum, minimum):
    for invalid in [minimum - 1, maximum + 1, True, False, 1.0, '1', None]:
        kw = dict(runs_kept=1, budget=0)
        batch = dict(run_id='x', seq=0, cost=0)
        (kw if field in kw else batch)[field] = invalid
        with pytest.raises((TypeError, ValueError)):
            select_cut([Batch(**batch)], **kw)
    if field in ('runs_kept', 'budget'):
        with pytest.raises((TypeError, ValueError)):
            select_cut([], **{**dict(runs_kept=1, budget=0), field: maximum + 1})


@pytest.mark.parametrize('run_id', ['', 'x' * 129, 'é' * 65, '\ud800',
                                     'a\x00', '\x7f', '\x85', None, b'x', 1])
def test_invalid_ids_including_discarded_prefix(run_id):
    with pytest.raises((TypeError, ValueError)):
        select_cut([Batch(run_id, 0, 0), Batch('new', 0, 0)], 1, 0)


@pytest.mark.parametrize('run_id', ['x' * MAX_ID_BYTES, 'é' * 64, '😀' * 32,
                                     '\u200d', ' ', 'é', 'e\u0301'])
def test_valid_unicode_ids_match_rust_control_semantics(run_id):
    assert select_cut([Batch(run_id, 0, 0)], 1, 0) == 0


def test_bounded_batches_and_input_types():
    data = [Batch('x', 0, U32_MAX)] * MAX_BATCHES
    assert select_cut(data, 1, U64_MAX) == 0
    with pytest.raises(ValueError, match='batches'):
        select_cut(data + [data[0]], 1, U64_MAX)
    for invalid in (None, 'abc', b'abc', iter(data), [object()], [{}]):
        with pytest.raises(TypeError):
            select_cut(invalid, 1, 0)


def test_interleaved_ids_rejected_even_outside_retained_tail():
    with pytest.raises(ValueError, match='interleaved'):
        select_cut([Batch(run, 0, 0) for run in ('a', 'b', 'a', 'new')], 1, 0)
    assert select_cut([Batch(run, 0, 0) for run in ('é', 'e\u0301')], 2, 0) == 0


def test_inputs_immutable_on_success_and_failure():
    data = batches([1, 2], [3])
    before = deepcopy(data)
    assert select_cut(data, 1, 0) == 2
    assert data == before
    assert select_cut(tuple(data), 2, 6) == 0
    invalid = data + [data[0]]
    before = deepcopy(invalid)
    with pytest.raises(ValueError):
        select_cut(invalid, 1, 0)
    assert invalid == before
    with pytest.raises(FrozenInstanceError):
        data[0].cost = 7


@pytest.fixture(scope='module')
def rust_reference(tmp_path_factory):
    """Compile the actual Rust selector, not a Python copy of its algorithm.

    No Cargo dependencies or provider calls. Toolchain-free SDK consumers can
    run every Python acceptance test; parity runs when rustc is installed.
    """
    rustc = shutil.which('rustc')
    if rustc is None:
        pytest.skip('Rust reference parity requires rustc')
    root = Path(__file__).resolve().parents[2]
    source = (root / 'memory/src/diary.rs').read_text()
    # Isolate the pure reference without pulling in diary storage or serde.
    ident = source[source.index('fn ident('):source.index('/// Deterministic first-person')]
    selector = source[source.index('fn run_starts('):source.index('#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub struct Policy')]
    program = r'''
use std::collections::BTreeSet;
use std::io::{self, BufRead};
const MAX_BATCHES: usize = 8192;
const MAX_ID_BYTES: usize = 128;
#[derive(Debug)]
enum Error { Invalid(&'static str), Limit(&'static str), Interleaved }
struct Batch { run_id: String, cost: u32 }
fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut words = line.split_whitespace();
        let runs = words.next().unwrap().parse::<usize>().unwrap();
        let budget = words.next().unwrap().parse::<u64>().unwrap();
        let mut batches = Vec::new();
        while let Some(id) = words.next() {
            let bytes: Vec<u8> = id.as_bytes().chunks(2).map(|p|
                u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap()).collect();
            let cost = words.next().unwrap().parse::<u32>().unwrap();
            batches.push(Batch { run_id: String::from_utf8(bytes).unwrap(), cost });
        }
        match select_cut(&batches, runs, budget) {
            Ok(cut) => println!("{cut}"),
            Err(_) => println!("error"),
        }
    }
}
'''
    directory = tmp_path_factory.mktemp('run-cut-rust')
    path = directory / 'reference.rs'
    path.write_text(program + ident + selector)
    executable = directory / 'reference'
    subprocess.run([rustc, '--edition=2021', '-A', 'dead_code', str(path), '-o',
                    str(executable)], check=True, capture_output=True, timeout=120)
    return executable


def test_rust_reference_parity(rust_reference):
    rng = random.Random(328)
    cases = []
    for costs in product((0, 1, 3, U32_MAX), repeat=3):
        for limit in (1, 2, 3, USIZE_MAX):
            for budget in (0, 1, 3, sum(costs), U64_MAX):
                cases.append((batches([costs[0]], [costs[1], costs[2]]), limit, budget))
    for _ in range(300):
        data = batches(*[[rng.randrange(20) for _ in range(rng.randrange(1, 5))]
                         for _ in range(rng.randrange(10))])
        cases.append((data, rng.randrange(1, 12), rng.randrange(100)))
    cases.extend([
        ([Batch('é' * 64, 0, U32_MAX)] * MAX_BATCHES, 1, U64_MAX),
        ([Batch('\u200d', 0, 1), Batch('new', 0, 0)], 2, 1),
        ([Batch(x, 0, 0) for x in ('a', 'b', 'a')], 1, 0),
        ([Batch('\x85', 0, 0)], 1, 0),
        ([Batch('x' * 129, 0, 0)], 1, 0),
        ([Batch('x', 0, 0)] * (MAX_BATCHES + 1), 1, 0),
        ([], 0, 0),
    ])
    lines, expected = [], []
    for data, limit, budget in cases:
        lines.append(f'{limit} {budget} ' + ' '.join(
            f'{b.run_id.encode().hex()} {b.cost}' for b in data))
        try:
            expected.append(str(select_cut(data, limit, budget)))
        except ValueError:
            expected.append('error')
    result = subprocess.run([str(rust_reference)], input='\n'.join(lines) + '\n',
                            text=True, capture_output=True, check=True, timeout=30)
    assert result.stdout.splitlines() == expected

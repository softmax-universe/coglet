"""Removed spec views, derived in memory; conformance/abi is the stored corpus.

Spec negatives retain their diagnostic metadata and spec-version provenance;
never substitute runtime timelines for these distinct contract oracles.
"""
import copy
from abi_timelines import _outputs

GENERATED = frozenset(('semantic-cases.fixture', 'llm-reply-trace.fixture',
                       'trace-cases.fixture', 'provenance-cases.fixture',
                       'boundary-receipts.fixture', 'heard-archive.fixture'))


def fixture(name):
    if name not in GENERATED:
        raise KeyError(name)
    if name == 'boundary-receipts.fixture':
        from build_boundary_receipts import generate
        value = generate(False)[0]
    elif name == 'heard-archive.fixture':
        from build_mc_contracts import heard_vectors
        value = heard_vectors()
    else:
        value = _outputs()['spec/fixtures/abi/' + name]
    return copy.deepcopy(value)

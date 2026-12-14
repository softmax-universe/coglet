"""Spec-only timelines generated in memory, never written into the checkout."""
from functools import lru_cache
from pathlib import Path
import runpy
import copy


@lru_cache(maxsize=1)
def _outputs():
    return runpy.run_path(str(Path(__file__).with_name('generate_abi.py')))['OUTPUTS']


def timeline(name):
    return copy.deepcopy(_outputs()['spec/fixtures/abi/' + name + '-timeline.fixture'])

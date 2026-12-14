"""Generate data-only catalog/grant conformance cases; no runtime claim."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def cases():
    vectors = json.loads((ROOT / 'spec/fixtures/abi/manifest-admission.fixture').read_text())
    return [
        {'name': 'manifest-' + case['name'], 'steps': [
            {'send': {'operation': 'abi.manifest_admit',
                      'manifest': dict(vectors['manifest'], **case['manifest']),
                      'catalog': vectors['entries'],
                      'grant': dict(vectors['grant'], **case['grant'])}},
            {'expect': {'admitted': case['error'] is None,
                        'reason': case['error'], 'instantiated': False},
             'within_ms': 200},
        ]}
        for case in vectors['cases']
    ]


if __name__ == '__main__':
    print(f'generated {len(cases())} manifest admission timelines in memory')

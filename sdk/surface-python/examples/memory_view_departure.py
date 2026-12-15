"""Offline Ann/Bob/Cy presentation -> recall -> rendering, no providers.

From sdk/surface-python, after installing this SDK: python3 examples/memory_view_departure.py
All metadata, payloads and name bindings here are assumed caller-authorized.
"""
from coglet_surface.memory_view_projection import (
    MemoryViewRecord, MemoryViewGroup, MemoryViewSharing, project_memory_view,
)
from coglet_surface.recall_selection import RecallRecord, select_recall
from coglet_surface.reader_perspective import render


def departure_demo() -> dict[str, tuple[str, ...]]:
    metadata = [MemoryViewRecord('m1', 'ann', ['ann', 'bob']),
                MemoryViewRecord('m2', 'cy')]
    payloads = [RecallRecord('m1', '{ann} gave {bob} the lantern and said "{ann} is kind"',
                             pinned=True),
                RecallRecord('m2', 'lantern oil is stored in the cellar', pinned=True)]
    before = [MemoryViewGroup('crew', MemoryViewSharing.SHARED, ['ann', 'bob', 'cy'])]
    after = [MemoryViewGroup('crew', MemoryViewSharing.SHARED, ['ann', 'bob'])]

    def replay(reader, groups):
        # IDs are presentation labels, not grants. These payloads were authorized
        # BEFORE projection; this filter must not be used to authorize a read.
        ids = set(project_memory_view(metadata, reader, groups=groups))
        hits = select_recall([r for r in payloads if r.id in ids], 'lantern', now_ms=0, seed=1)
        return tuple(render(h.text, reader, [('ann', 'Annie')]) for h in hits)

    result = {
        'ann before': replay('ann', before),
        'bob before': replay('bob', before),
        'cy before': replay('cy', before),
        'ann after': replay('ann', after),
        'bob after': replay('bob', after),
        'cy after': replay('cy', after),
    }
    assert result['ann before'][0] == 'You gave bob the lantern and said "{ann} is kind"'
    assert result['bob before'][0] == 'Annie gave you the lantern and said "{ann} is kind"'
    assert len(result['cy before']) == 2
    assert result['ann after'] == (result['ann before'][0],)
    assert result['bob after'] == (result['bob before'][0],)
    assert result['cy after'] == ('lantern oil is stored in the cellar',)
    assert replay('bob', before) == result['bob before']  # exact offline replay
    assert metadata[0].witness_ids == ['ann', 'bob']
    assert metadata[1].witness_ids == ()  # no group-only witness transfer
    return result


if __name__ == '__main__':
    for label, lines in departure_demo().items():
        print(label + ':')
        for line in lines:
            print('  ' + line)

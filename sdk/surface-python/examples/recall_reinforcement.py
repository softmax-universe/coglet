"""Run with an installed SDK; no provider, storage or clock is used."""
from dataclasses import asdict
import json

from coglet_surface.recall_selection import DAY_MS, RecallRecord, select_recall
from coglet_surface.recall_reinforcement import (
    RecallMemory, initialize_recall, touch_recall,
)


def replay(serialized):
    payload = json.loads(serialized)
    records = []
    for row in payload['records']:
        row['record'] = RecallRecord(**row['record'])
        records.append(RecallMemory(**row))
    hits = select_recall([row.record for row in records], 'blue notebook',
                         now_ms=payload['now_ms'], seed=payload['seed'])
    # Application decision: only the pinned promise was actually used.
    # Do not automatically treat all selected hits as uses.
    used_ids = [hit.id for hit in hits if hit.id == 'promise']
    updated = touch_recall(records, used_ids, now_ms=payload['now_ms'],
                           clock_ms=payload['clock_ms'])
    assert all(row.uses == 0 for row in records), 'selection/touch mutated input'
    return json.dumps({'hits': [asdict(hit) for hit in hits],
                       'next': asdict(updated)}, sort_keys=True)


def main():
    # Already-authorized inputs only. These labels grant no access rights.
    records = [initialize_recall('episode', 'Saw a blue notebook', kind='episode', now_ms=0),
               initialize_recall('promise', 'Bring the blue notebook', kind='fact',
                                 now_ms=0, pinned=True)]
    serialized = json.dumps({'records': [asdict(row) for row in records],
                             'clock_ms': 0, 'now_ms': 10 * DAY_MS, 'seed': 0})
    live, offline = replay(serialized), replay(serialized)
    assert live == offline
    print(live)
    print('Offline replay identical; only explicitly used promise reinforced.')


if __name__ == '__main__':
    main()

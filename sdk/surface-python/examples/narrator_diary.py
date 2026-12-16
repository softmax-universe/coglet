"""Run offline: PYTHONPATH=sdk/surface-python python3 <this file>."""
from coglet_surface.narrator_diary import Diary, Entry, select_context
from coglet_surface.run_compaction import Batch, select_cut


def main():
    # These records and transcript chunks are explicitly supplied by the caller.
    diary = Diary(max_entries=2, max_bytes=512, max_recorded_runs=10)
    diary = diary.append(Entry('first', 0, 'I attempted the task.'))
    diary = diary.append(Entry('second', 1, 'I finished the task.'))
    batches = [Batch('first', 0, 10), Batch('first', 1, 10), Batch('second', 2, 10)]
    transcript = ('Attempt failed.', 'Retried.', 'Task completed.')
    cut = select_cut(batches, runs_kept=1, budget=10)
    assert cut == 2  # only whole first run is cut
    frozen = diary.freeze(0, 1, max_bytes=128)
    context = select_context(frozen, transcript[cut:], max_bytes=512)
    # Caller chooses whether/how to consume context; it is not an injected prompt.
    assert context.transcript == ('Task completed.',)
    assert context.diary.entries[0].run_id == 'first'
    later = diary.append(Entry('third', 2, 'I checked the result.'))
    assert later.first_sequence == 1
    assert select_context(frozen, transcript[cut:], max_bytes=512) == context
    print('narrator diary: whole-run cut and frozen replay passed')


if __name__ == '__main__':
    main()

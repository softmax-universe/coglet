"""Real-process regression: comparison setup never depends on adapter wall time.

Observe startup and both timeline phases without replacing protocol I/O, clocks,
or assertions. check_fixture_clock still owns the wall-budget negative control.
"""
import asyncio
import sys

import check_fixture_clock as comparison


async def main(binary):
    original_peer = comparison.Peer
    original_timeline = comparison.timeline
    phases = []
    expected = False

    class ObservedPeer(original_peer):
        async def start(self):
            await super().start()
            assert self.clock_writer is not None, (
                'comparison setup depends on real-time adapter clock')

    async def observed_timeline(peer, case):
        setup = len(case['steps']) == 6
        assert peer.clock_writer is not None, 'adapter clock disconnected'
        assert peer.impl['fixture_clock'] is (True if setup else expected)
        phases.append(('setup' if setup else 'suffix', peer.impl['fixture_clock']))
        try:
            return await original_timeline(peer, case)
        finally:
            if setup:
                assert peer.fixture_time == 100000, peer.fixture_time

    comparison.Peer = ObservedPeer
    comparison.timeline = observed_timeline
    try:
        for expected in (False, True):
            await comparison.check(binary, expected)
    finally:
        comparison.Peer = original_peer
        comparison.timeline = original_timeline
    assert phases == [('setup', True), ('suffix', False),
                      ('setup', True), ('suffix', True)], phases
    print('PASS real-process setup clock independence and distinct suffix budgets')


if __name__ == '__main__':
    asyncio.run(main(sys.argv[1]))

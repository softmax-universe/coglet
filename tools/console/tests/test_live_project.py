"""Bound tests for LiveExport.project: limits, identities, layout, dedup, edges.

Test-only; calls project() directly on in-memory values (no filesystem).
"""
import copy
import json
from pathlib import Path
import sys
import time
import unittest
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from schema import validate
from live import LiveExport
from schema import parse

H = 'aa' * 32
SESSION = 'ee' * 32


def hx(n, width=64):
    return ('%x' % n).rjust(width, '0')


def coglet(n):
    return 'coglet:' + hx(n)


def device(n):
    return hx(n + 0x1000)


def surface(n):
    return 'surface:' + hx(n + 0x2000)


def event(target, source=None, seq='1', kind='k', corr='11' * 16):
    return {'source': source or surface(0), 'target': target, 'seq': seq,
            'kind': kind, 'correlation_id': corr}


def target(n, dev=None, events=None, connected=True, status=None):
    t = {'coglet': coglet(n), 'device': dev or device(0), 'connected': connected,
         'events': [] if events is None else events}
    if status is not None:
        t['status'] = status
    return t


def export(targets=None, **extra):
    v = {'version': 1, 'published_at': int(time.time()), 'session': SESSION,
         'hub': H, 'targets': targets if targets is not None else [target(1)]}
    v.update(extra)
    return v


class ProjectTests(unittest.TestCase):
    def setUp(self):
        self.live = LiveExport('/nonexistent/never-opened.json')

    def project(self, v):
        return self.live.project(v)

    def node(self, result, id_):
        return next(n for n in result['topology']['nodes'] if n['id'] == id_)

    def assertRejects(self, v, msg=None):
        with self.assertRaises(ValueError) as ctx:
            self.project(v)
        if msg:
            self.assertIn(msg, str(ctx.exception))

    # --- target count bound -------------------------------------------------
    def test_target_count_bounds_1_to_16(self):
        self.assertRejects(export([]), 'target bound')
        one = self.project(export([target(1)]))
        self.assertEqual(len([n for n in one['topology']['nodes'] if n['kind'] == 'coglet']), 1)
        sixteen = self.project(export([target(i) for i in range(16)]))
        self.assertEqual(len([n for n in sixteen['topology']['nodes'] if n['kind'] == 'coglet']), 16)
        self.assertRejects(export([target(i) for i in range(17)]), 'target bound')

    def test_targets_must_be_a_list(self):
        for bad in (None, {}, 'x', 1, ({'coglet': coglet(1)},)):
            with self.subTest(bad=bad):
                v = export(); v['targets'] = bad
                self.assertRejects(v, 'target bound')
        v = export(); del v['targets']
        self.assertRejects(v, 'target bound')

    # --- hub / session identity --------------------------------------------
    def test_hub_and_session_identity_regex(self):
        bad = ['', 'a' * 63, 'a' * 65, 'A' * 64, 'g' * 64, ' ' + 'a' * 63,
               'a' * 64 + '\n', 'hub:' + 'a' * 64, None, 5, ['a' * 64]]
        for b in bad:
            with self.subTest(hub=b):
                v = export(); v['hub'] = b
                self.assertRejects(v, 'router identity')
            with self.subTest(session=b):
                v = export(); v['session'] = b
                self.assertRejects(v, 'producer session')
        v = export(); del v['hub']
        self.assertRejects(v, 'router identity')
        v = export(); del v['session']
        self.assertRejects(v, 'producer session')
        ok = self.project(export())
        self.assertEqual((ok['hub'], ok['session']), (H, SESSION))

    # --- target identity ----------------------------------------------------
    def test_coglet_identity_regex(self):
        bad = ['', 'cc' * 32, 'coglet:' + 'c' * 63, 'coglet:' + 'c' * 65,
               'coglet:' + 'C' * 64, 'coglet:' + 'z' * 64, 'surface:' + 'c' * 64,
               'coglet:' + 'c' * 64 + '\n', None, 7]
        for b in bad:
            with self.subTest(coglet=b):
                t = target(1); t['coglet'] = b
                self.assertRejects(export([t]), 'target identity')

    def test_device_identity_regex_and_connected_must_be_bool(self):
        for b in ['', 'b' * 63, 'b' * 65, 'B' * 64, 'x' * 64, 'b' * 64 + '\n', None, 3]:
            with self.subTest(device=b):
                t = target(1); t['device'] = b
                self.assertRejects(export([t]), 'target identity')
        for b in [1, 0, 'true', None, [], 1.0]:
            with self.subTest(connected=b):
                t = target(1); t['connected'] = b
                self.assertRejects(export([t]), 'target identity')
        t = target(1); del t['connected']
        self.assertRejects(export([t]), 'target identity')

    def test_duplicate_coglet_rejected_even_across_devices(self):
        a, b = target(1, device(0)), target(1, device(1))
        self.assertRejects(export([a, b]), 'target identity')
        self.assertRejects(export([target(1), target(1)]), 'target identity')

    def test_connection_and_status_derivation(self):
        r = self.project(export([
            target(1, connected=True, status={'state': 'running', 'step': '3'}),
            target(2, connected=False, status={'state': 'stopped'}),
            target(3, status={'state': 'weird'}),
            target(4, status='running'),
            target(5),
        ]))
        n1, n2, n3, n4, n5 = (self.node(r, coglet(i)) for i in range(1, 6))
        self.assertEqual((n1['status'], n1['connection']), ('running', 'connected'))
        self.assertEqual(n1['state'], {'state': 'running', 'step': '3'})
        self.assertEqual((n2['status'], n2['connection']), ('stopped', 'disconnected'))
        for n in (n3, n4, n5):
            self.assertEqual(n['status'], 'unknown')
        self.assertEqual(n3['state'], {'state': 'weird'})
        for n in (n4, n5):
            self.assertEqual(n['state'], 'unknown: fresh health not available')

    def test_paused_and_faulted_stay_valid_topology(self):
        r = self.project(export([target(1, status={'state': 'paused'}),
                                 target(2, status={'state': 'faulted'})]))
        for i, word in ((1, 'paused'), (2, 'faulted')):
            n = self.node(r, coglet(i))
            self.assertEqual((n['status'], n['state']), ('unknown', {'state': word}))
        validate(r['topology'])

    # --- event bounds -------------------------------------------------------
    def test_event_list_bound_64(self):
        c = coglet(1)
        ok = self.project(export([target(1, events=[event(c, seq=str(i)) for i in range(64)])]))
        self.assertEqual(len(ok['events']), 64)
        self.assertRejects(export([target(1, events=[event(c, seq=str(i)) for i in range(65)])]), 'event bound')
        for bad in (None, {}, 'x', 5):
            t = target(1); t['events'] = bad
            with self.subTest(events=bad):
                self.assertRejects(export([t]), 'event bound')
        t = target(1); del t['events']
        self.assertRejects(export([t]), 'event bound')

    def test_event_bound_is_per_target_not_global(self):
        ts = [target(i, events=[event(coglet(i), seq=str(j)) for j in range(64)]) for i in range(3)]
        self.assertEqual(len(self.project(export(ts))['events']), 192)

    def test_event_metadata_validation(self):
        c = coglet(1)
        good = event(c)
        self.assertEqual(len(self.project(export([target(1, events=[good])]))['events']), 1)
        mutations = {
            'target-mismatch': {'target': coglet(2)},
            'target-missing': {'target': None},
            'source-no-prefix': {'source': 'dd' * 32},
            'source-bad-prefix': {'source': 'device:' + 'dd' * 32},
            'source-short': {'source': 'surface:' + 'd' * 63},
            'source-long': {'source': 'surface:' + 'd' * 65},
            'source-upper': {'source': 'surface:' + 'D' * 64},
            'source-trailing-newline': {'source': 'surface:' + 'd' * 64 + '\n'},
            'source-type': {'source': 5},
            'kind-type': {'kind': 5},
            'kind-too-long': {'kind': 'k' * 257},
            'seq-int': {'seq': 5},
            'seq-empty': {'seq': ''},
            'seq-signed': {'seq': '-1'},
            'seq-float': {'seq': '1.0'},
            'seq-21-digits': {'seq': '1' * 21},
            'seq-over-u64': {'seq': str(2 ** 64)},
            'seq-newline': {'seq': '1\n'},
            'corr-short': {'correlation_id': '11' * 15},
            'corr-31': {'correlation_id': '1' * 31},
            'corr-33': {'correlation_id': '1' * 33},
            'corr-newline': {'correlation_id': '1' * 32 + '\n'},
            'corr-long': {'correlation_id': '11' * 17},
            'corr-upper': {'correlation_id': 'AA' * 16},
            'corr-type': {'correlation_id': 5},
        }
        for name, change in mutations.items():
            with self.subTest(name):
                e = dict(good); e.update(change)
                self.assertRejects(export([target(1, events=[e])]), 'event metadata')
        for key in ('target', 'source', 'kind', 'seq', 'correlation_id'):
            with self.subTest(missing=key):
                e = dict(good); del e[key]
                self.assertRejects(export([target(1, events=[e])]), 'event metadata')
        for bad in (None, 'x', 5, []):
            with self.subTest(event=bad):
                self.assertRejects(export([target(1, events=[bad])]), 'event metadata')

    def test_event_edge_values_accepted(self):
        c = coglet(1)
        for seq in ('0', '00', '0' * 20, str(2 ** 64 - 1), '18446744073709551615'):
            with self.subTest(seq=seq):
                self.project(export([target(1, events=[event(c, seq=seq)])]))
        self.project(export([target(1, events=[event(c, kind='')])]))
        self.project(export([target(1, events=[event(c, kind='k' * 256)])]))
        for prefix in ('surface', 'coglet', 'hub'):
            self.project(export([target(1, events=[event(c, source=prefix + ':' + 'd' * 64)])]))

    def test_event_seq_preserved_as_string_and_events_passed_through(self):
        c = coglet(1)
        e = event(c, seq=str(2 ** 64 - 1))
        r = self.project(export([target(1, events=[e])]))
        self.assertEqual(r['events'], [e])
        self.assertIsInstance(r['events'][0]['seq'], str)

    def test_events_ordered_by_target_then_event(self):
        ts = [target(1, events=[event(coglet(1), seq='1'), event(coglet(1), seq='2')]),
              target(2, events=[event(coglet(2), seq='3')])]
        r = self.project(export(ts))
        self.assertEqual([e['seq'] for e in r['events']], ['1', '2', '3'])

    # --- multi-device layout ------------------------------------------------
    def test_devices_deduplicated_and_world_children_ordered(self):
        d0, d1 = device(0), device(1)
        r = self.project(export([target(1, d0), target(2, d1), target(3, d0)]))
        world = self.node(r, 'world')
        self.assertEqual(world['children'], [d0, d1, 'traffic'])
        self.assertEqual(self.node(r, 'runtime:' + d0)['children'], [coglet(1), coglet(3)])
        self.assertEqual(self.node(r, 'runtime:' + d1)['children'], [coglet(2)])
        self.assertEqual(len([n for n in r['topology']['nodes'] if n['kind'] == 'device']), 2)
        self.assertEqual(len([n for n in r['topology']['nodes'] if n['kind'] == 'runtime']), 2)

    def test_device_grid_positions_wrap_every_three(self):
        ts = [target(i, device(i)) for i in range(7)]
        r = self.project(export(ts))
        for i in range(6):
            p = self.node(r, device(i))['position']
            self.assertEqual(p, {'x': 30 + 210 * (i % 3), 'y': 45 + 130 * (i // 3)}, i)
        # The 7th skips the bottom left cell, which the traffic card covers.
        self.assertEqual(self.node(r, device(6))['position'], {'x': 240, 'y': 305})
        self.assertEqual(self.node(r, 'runtime:' + device(0))['position'], {'x': 35, 'y': 60})

    def test_coglet_grid_positions_within_runtime(self):
        ts = [target(i) for i in range(1, 8)]
        r = self.project(export(ts))
        for k in range(7):
            p = self.node(r, coglet(k + 1))['position']
            self.assertEqual(p, {'x': 30 + 210 * (k % 3), 'y': 45 + 130 * (k // 3)}, k)

    def assertCardsInViewAndVisible(self, positions):
        """Cards are 170x88 in a 700x446 view; later ones are drawn on top."""
        for i, p in enumerate(positions):
            self.assertTrue(0 <= p['x'] <= 700 - 170 and 0 <= p['y'] <= 446 - 88, p)
            later = positions[i + 1:]
            self.assertTrue(any(
                not any(q['x'] <= x < q['x'] + 170 and q['y'] <= y < q['y'] + 88 for q in later)
                for x in range(p['x'], p['x'] + 170, 5)
                for y in range(p['y'], p['y'] + 88, 2)), (i, p))

    def test_up_to_16_coglet_and_device_cards_stay_in_view(self):
        for count in range(1, 17):
            for devices in sorted({1, min(count, 2), count}):
                with self.subTest(targets=count, devices=devices):
                    r = self.project(export([target(i, device(i % devices)) for i in range(count)]))
                    for d in range(devices):
                        held = self.node(r, 'runtime:' + device(d))['children']
                        self.assertCardsInViewAndVisible([self.node(r, c)['position'] for c in held])
                    traffic = self.node(r, 'traffic')
                    cards = [self.node(r, device(d))['position'] for d in range(devices)]
                    self.assertCardsInViewAndVisible(cards + [traffic['position']])
                    for p in cards:
                        self.assertFalse(self.overlaps(p, traffic['position']), p)
                    # Coglets of different devices can share a place in the traffic view.
                    for c in traffic['children']:
                        p = self.node(r, c)['position']
                        self.assertTrue(0 <= p['x'] <= 530 and 0 <= p['y'] <= 358, p)

    def test_labels_truncate_identities(self):
        r = self.project(export([target(1)]))
        self.assertEqual(self.node(r, device(0))['label'], device(0)[:12])
        self.assertEqual(self.node(r, 'runtime:' + device(0))['label'], 'Runtime ' + device(0)[:8])
        self.assertEqual(self.node(r, coglet(1))['label'], coglet(1)[7:19])
        self.assertEqual(r['topology']['title'], 'Console · live router ' + H[:12])

    def test_layout_regions_per_device_index(self):
        d0, d1, d2 = device(0), device(1), device(2)
        r = self.project(export([target(1, d0), target(2, d1), target(3, d2), target(4, d1)]))
        regions = r['topology']['layout']['regions']
        self.assertEqual(regions[0], {'id': 'live-world', 'node': 'world', 'x': 30, 'y': 40})
        self.assertEqual(regions[1], {'id': 'live-traffic', 'node': 'traffic', 'x': 790, 'y': 40})
        runtimes = regions[2:]
        self.assertEqual(len(runtimes), 3)
        for i, d in enumerate((d0, d1, d2)):
            self.assertEqual(runtimes[i], {'id': 'live-' + str(i), 'node': 'runtime:' + d, 'x': 30 + 760 * i, 'y': 570})

    def test_sixteen_devices_validate_against_schema(self):
        r = self.project(export([target(i, device(i)) for i in range(16)]))
        parse(json.dumps(r['topology']).encode())
        self.assertEqual(len(r['topology']['layout']['regions']), 18)

    # --- surface source dedup ----------------------------------------------
    def test_surface_node_created_once_across_events_and_targets(self):
        s = surface(0)
        ts = [target(1, device(0), [event(coglet(1), s, '1'), event(coglet(1), s, '2')]),
              target(2, device(1), [event(coglet(2), s, '3')])]
        r = self.project(export(ts))
        surfaces = [n for n in r['topology']['nodes'] if n['kind'] == 'surface']
        self.assertEqual([n['id'] for n in surfaces], [s])
        self.assertEqual(surfaces[0]['label'], s[:24])
        # Attached to the device of the first target that observed it only.
        self.assertEqual(self.node(r, device(0))['children'], ['runtime:' + device(0), s])
        self.assertNotIn(s, self.node(r, device(1))['children'])
        parse(json.dumps(r['topology']).encode())

    def test_distinct_surfaces_each_get_a_node(self):
        s1, s2 = surface(1), surface(2)
        r = self.project(export([target(1, events=[event(coglet(1), s1), event(coglet(1), s2)])]))
        self.assertEqual([n['id'] for n in r['topology']['nodes'] if n['kind'] == 'surface'], [s1, s2])
        self.assertEqual(self.node(r, device(0))['children'], ['runtime:' + device(0), s1, s2])

    def surface_positions(self, count, dev=0):
        events = [event(coglet(1), surface(i)) for i in range(count)]
        r = self.project(export([target(1, device(dev), events)]))
        parse(json.dumps(r['topology']).encode())
        return [self.node(r, surface(i))['position'] for i in range(count)]

    @staticmethod
    def overlaps(a, b):
        # A card is 170x88; its I/O ports reach one unit past each side.
        return abs(a['x'] - b['x']) < 172 and abs(a['y'] - b['y']) < 88

    def assertInDragBounds(self, positions):
        for p in positions:
            self.assertTrue(12 <= p['x'] <= 510 and 24 <= p['y'] <= 300, p)

    def test_eight_surfaces_do_not_overlap_each_other_or_the_runtime(self):
        positions = self.surface_positions(8)
        self.assertInDragBounds(positions)
        runtime = {'x': 35, 'y': 60}
        for i, a in enumerate(positions):
            self.assertFalse(self.overlaps(a, runtime), a)
            for b in positions[i + 1:]:
                self.assertFalse(self.overlaps(a, b), (a, b))

    def test_surfaces_beyond_eight_step_and_repeat_after_32(self):
        positions = self.surface_positions(33)
        self.assertInDragBounds(positions)
        self.assertEqual(len({(p['x'], p['y']) for p in positions[:32]}), 32)
        for p in positions:
            self.assertFalse(self.overlaps(p, {'x': 35, 'y': 60}), p)
        self.assertEqual(positions[32], positions[0])

    def test_each_device_starts_its_own_surface_grid(self):
        ts = [target(1, device(0), [event(coglet(1), surface(1)), event(coglet(1), surface(2))]),
              target(2, device(1), [event(coglet(2), surface(3)), event(coglet(2), surface(4))]),
              target(3, device(0), [event(coglet(3), surface(5))])]
        r = self.project(export(ts))
        p1, p2, p3, p4, p5 = (self.node(r, surface(i))['position'] for i in range(1, 6))
        self.assertEqual((p3, p4), (p1, p2))
        # A second target on the first device continues that device's grid.
        self.assertEqual([p1, p2, p5], self.surface_positions(3))
        parse(json.dumps(r['topology']).encode())

    def test_non_surface_sources_create_no_node(self):
        c = coglet(1)
        srcs = ['coglet:' + 'd' * 64, 'hub:' + 'd' * 64]
        r = self.project(export([target(1, events=[event(c, s) for s in srcs])]))
        self.assertEqual([n for n in r['topology']['nodes'] if n['kind'] == 'surface'], [])
        self.assertEqual(r['topology']['edges'], [])

    def test_surface_sources_are_included_in_traffic_assembly(self):
        s = surface(0)
        r = self.project(export([target(1), target(2, events=[event(coglet(2), s)])]))
        traffic = self.node(r, 'traffic')
        self.assertEqual(traffic['kind'], 'assembly')
        self.assertEqual(traffic['children'], [n['id'] for n in r['topology']['nodes'] if n['kind'] in ('surface', 'coglet')])
        self.assertEqual(set(traffic['children']), {coglet(1), coglet(2), s})
        self.assertIn('traffic', self.node(r, 'world')['children'])

    # --- edge derivation ----------------------------------------------------
    def test_edges_deduplicated_and_sorted(self):
        s1, s2 = surface(1), surface(2)
        evs1 = [event(coglet(1), s2, '1'), event(coglet(1), s1, '2'), event(coglet(1), s2, '3')]
        evs2 = [event(coglet(2), s1, '4'), event(coglet(2), s1, '5')]
        r = self.project(export([target(1, events=evs1), target(2, events=evs2)]))
        edges = r['topology']['edges']
        self.assertEqual([(e['source'], e['target']) for e in edges],
                         sorted({(s1, coglet(1)), (s2, coglet(1)), (s1, coglet(2))}))
        self.assertEqual([e['id'] for e in edges], ['flow-0', 'flow-1', 'flow-2'])
        for e in edges:
            self.assertEqual((e['flow'], e['label']), ('idle', 'Observed router delivery'))
        self.assertEqual(len(r['events']), 5)

    def test_edges_only_for_sources_with_known_nodes(self):
        c1, c2 = coglet(1), coglet(2)
        known_coglet = 'coglet:' + hx(2)  # a coglet node that exists in this export
        unknown_coglet = 'coglet:' + 'f' * 64
        unknown_hub = 'hub:' + 'f' * 64
        evs = [event(c1, known_coglet), event(c1, unknown_coglet), event(c1, unknown_hub)]
        r = self.project(export([target(1, events=evs), target(2)]))
        self.assertEqual([(e['source'], e['target']) for e in r['topology']['edges']], [(c2, c1)])

    def test_no_events_means_no_edges(self):
        self.assertEqual(self.project(export())['topology']['edges'], [])

    def test_edges_reference_existing_nodes_and_schema_accepts(self):
        s = surface(0)
        r = self.project(export([target(1, events=[event(coglet(1), s)]), target(2, device(1))]))
        ids = {n['id'] for n in r['topology']['nodes']}
        for e in r['topology']['edges']:
            self.assertIn(e['source'], ids)
            self.assertIn(e['target'], ids)
        parse(json.dumps(r['topology']).encode())

    # --- presence -----------------------------------------------------------
    def test_presence_requires_matching_hub_attention_and_scope(self):
        c1, c2 = coglet(1), coglet(2)
        base = {'cogent': 'hub:' + H, 'attention': c1, 'present': [c2], 'limit': 4, 'revision': 7}
        r = self.project(export([target(1), target(2)], presence=base))
        self.assertEqual(r['topology']['presence'], {'known': True, 'attention': c1, 'present': [c2], 'limit': 4})
        self.assertEqual(r['presence_revision'], '7')
        cases = {
            'wrong-hub': {'cogent': 'hub:' + 'bb' * 32},
            'no-prefix': {'cogent': H},
            'attention-out-of-scope': {'attention': coglet(9)},
            'attention-none': {'attention': None},
            'present-out-of-scope': {'present': [c2, coglet(9)]},
            'present-not-list': {'present': c2},
        }
        for name, change in cases.items():
            with self.subTest(name):
                p = dict(base); p.update(change)
                r = self.project(export([target(1), target(2)], presence=p))
                self.assertEqual(r['topology']['presence'], {'known': False, 'attention': None, 'present': [], 'limit': 0})
                self.assertIsNone(r['presence_revision'])
        for p in (None, 'x', [], 5):
            with self.subTest(presence=p):
                r = self.project(export(presence=p))
                self.assertFalse(r['topology']['presence']['known'])

    # --- router telemetry ---------------------------------------------------
    def telemetry(self, fields, **extra):
        """Metrics of the coglet and world nodes; None where the world has none."""
        r = self.project(export([dict(target(1), **fields)], **extra))
        parse(json.dumps(r['topology']).encode())
        return self.node(r, coglet(1))['metrics'], self.node(r, 'world').get('metrics')

    @staticmethod
    def reply(summary):
        return {'turn_latency': {'capacity': 128, 'turns': [], 'rolling': {'submit_to_first_reply_ms': summary}}}

    def test_present_telemetry_reaches_coglet_and_world_metrics(self):
        fields = dict(self.reply({'count': 3, 'p50': 420, 'p95': 900}), usage={'tokens_per_min': 1200})
        self.assertEqual(self.telemetry(fields, process={'cpu_pct': 12.5, 'rss_bytes': 157286400}),
                         ({'tokens_per_min': 1200, 'submit_to_first_reply_ms': {'count': 3, 'p50': 420, 'p95': 900}},
                          {'cpu_pct': 12.5, 'rss_bytes': 157286400}))

    def test_measured_zero_is_a_value(self):
        fields = dict(self.reply({'count': 1, 'p50': 0, 'p95': 0}), usage={'tokens_per_min': 0})
        self.assertEqual(self.telemetry(fields, process={'cpu_pct': 0.0, 'rss_bytes': 0}),
                         ({'tokens_per_min': 0, 'submit_to_first_reply_ms': {'count': 1, 'p50': 0, 'p95': 0}},
                          {'cpu_pct': 0.0, 'rss_bytes': 0}))

    def test_older_router_without_telemetry_fields(self):
        self.assertEqual(self.telemetry({}), ({}, None))

    def test_null_telemetry_is_left_out(self):
        for fields, process in (
            ({'usage': None, 'turn_latency': None}, None),
            ({'usage': {'tokens_per_min': None}, 'turn_latency': {'rolling': None}}, {'cpu_pct': None, 'rss_bytes': None}),
            (self.reply(None), {}),
            (self.reply({'count': 0, 'p50': None, 'p95': None}), {}),
            (self.reply({'count': 2, 'p50': None, 'p95': None}), {}),
        ):
            with self.subTest(fields=fields, process=process):
                self.assertEqual(self.telemetry(fields, process=process), ({}, None))
        # A first export has a memory figure but no CPU share yet.
        self.assertEqual(self.telemetry({}, process={'cpu_pct': None, 'rss_bytes': 5})[1], {'rss_bytes': 5})
        self.assertEqual(self.telemetry(self.reply({'count': 2, 'p50': 7, 'p95': None}))[0],
                         {'submit_to_first_reply_ms': {'count': 2, 'p50': 7}})

    def test_invalid_telemetry_is_dropped(self):
        for bad in (True, '5', [5], {}, -1, float('nan'), float('inf'), 1e16, 10 ** 400):
            with self.subTest(bad=bad):
                self.assertEqual(self.telemetry({'usage': {'tokens_per_min': bad}},
                                                process={'cpu_pct': bad, 'rss_bytes': bad}), ({}, None))
                self.assertEqual(self.telemetry(self.reply({'count': bad, 'p50': 1, 'p95': 2}))[0], {})
                self.assertEqual(self.telemetry(self.reply({'count': 1, 'p50': bad, 'p95': bad}))[0], {})
        for bad in ('x', 5, []):
            with self.subTest(container=bad):
                for fields in ({'usage': bad}, {'turn_latency': bad}, {'turn_latency': {'rolling': bad}}, self.reply(bad)):
                    self.assertEqual(self.telemetry(fields, process=bad), ({}, None))

    # --- result shape / purity ---------------------------------------------
    def test_result_envelope_and_input_not_mutated(self):
        v = export([target(1, events=[event(coglet(1))])], presence={'cogent': 'hub:' + H, 'attention': coglet(1), 'present': [], 'limit': 1, 'revision': 1})
        before = copy.deepcopy(v)
        r = self.project(v)
        self.assertEqual(v, before)
        self.assertEqual(set(r), {'topology', 'events', 'session', 'hub', 'published_at', 'presence_revision'})
        self.assertEqual(r['published_at'], v['published_at'])
        self.assertEqual(r['topology']['root'], 'world')
        self.assertEqual(r['topology']['schemaVersion'], 1)
        self.assertEqual(self.node(r, coglet(1))['logs'], 'Not requested: use Read log tail (explicit authorized observation)')
        self.assertEqual(self.node(r, coglet(1))['metrics'], {})

    def test_rejection_is_valueerror_not_partial_for_late_bad_target(self):
        ts = [target(1), target(2), {'coglet': 'nope', 'device': device(0), 'connected': True, 'events': []}]
        self.assertRejects(export(ts), 'target identity')


if __name__ == '__main__':
    unittest.main()

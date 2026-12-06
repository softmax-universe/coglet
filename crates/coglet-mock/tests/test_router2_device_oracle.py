"""Parser/literal controls only; live evidence is required by the lane runner."""
import copy
import importlib.util
import sys
import unittest
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))
spec = importlib.util.spec_from_file_location('device_oracle', HERE / 'router2_publication_device_oracle.py')
assert spec is not None and spec.loader is not None
oracle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oracle)


class DeviceOracleControls(unittest.TestCase):
    def test_literal_payload_sign_and_nan_arithmetic(self):
        self.assertEqual(oracle.message(0xfff8000000000042),
                         'fff8000000000042fff80000000000427ff8000000000000'
                         '00000000ffc1234500000000ffc12345000000007fc00000')
        self.assertEqual(oracle.message(0x3ff0000000000000),
                         '3ff0000000000000bff00000000000004000000000000000'
                         '00000000ffc1234500000000ffc12345000000007fc00000')

    def test_strict_original_frame_chain(self):
        def frame(previous, number):
            value = dict(previous=previous, state=dict(n=number), journal=None)
            value['hash'] = oracle.sha(oracle.model.wire.encode(value))
            encoded = oracle.model.wire.encode(value)
            return len(encoded).to_bytes(4, 'big') + encoded, value
        first, one = frame(None, 1)
        second, two = frame(one['hash'], 2)
        self.assertEqual(oracle.read_frames(first + second), [one, two])
        for damaged in (b'', first[:-1], first + b'\x00', second + first,
                        first + second[:-1] + bytes([second[-1] ^ 1])):
            with self.assertRaises((ValueError, KeyError, TypeError)):
                oracle.read_frames(damaged)

    @staticmethod
    def operation_fixture(step=0, is_step=True):
        # Synthetic parser controls, never exported or counted as native proof.
        request: dict[str, Any] = dict(method='manage.step' if is_step else 'hub.inbox', target='coglet:test',
                       correlation_id='b2' * 16, params={})
        if is_step:
            request['context'] = dict(actor='hub:test')
        else:
            request['params']['actor'] = 'hub:test'
        failed = is_step and step == 2
        receipt = dict(operation_id=request['correlation_id'], state='failed' if failed else 'applied',
                       step=None if failed else step if is_step else max(step - 1, 0),
                       error=dict(code='unavailable', message='unavailable', retryable=False) if failed else None)
        response = dict(step=step, receipt=receipt) if is_step else None
        saved: dict[str, Any] = dict(request=request, scope=dict(actor='hub:test', method=request['method']),
                     receipt=receipt, response=response,
                     intent=oracle.sha(oracle.model.wire.encode(dict(method=request['method'],
                         target=request['target'], params=request['params'], context=request.get('context')))))
        if is_step and not failed:
            saved['completed_trace'] = '11' * 16
        def exchange(req, result):
            return dict(request=req, reply=dict(type='reply', correlation_id=req['correlation_id'], result=result))
        wire = [exchange(request, dict(operation_id=request['correlation_id'], state='queued', step=None, error=None)),
                exchange(request, response if is_step else receipt),
                exchange(dict(method='hub.receipt', params=dict(operation_id=request['correlation_id']),
                              correlation_id='f1' * 16), receipt)]
        common = dict(operation_id=request['correlation_id'], actor='hub:test', ticket=None,
                      method=request['method'], target=request['target'])
        audit = [dict(common, step=max(step - 1, 0), before_hash='input' if is_step else 'before',
                      after_hash='input' if is_step else 'before', outcome='queued'),
                 dict(common, step=step if is_step else max(step - 1, 0), before_hash='before',
                      after_hash='output' if is_step else 'input', outcome=receipt['state'])]
        return [saved, request, wire, audit, step, 'before', 'input', 'output']

    def test_exact_receipt_response_and_audit_schedule(self):
        for step in range(3):
            for is_step in (False, True):
                with self.subTest(step=step, is_step=is_step):
                    oracle.operation(*self.operation_fixture(step, is_step))

    def test_receipt_and_outer_step_cannot_consistently_lie(self):
        args = self.operation_fixture()
        # All retained/wire aliases deliberately agree on the same wrong step.
        args[0]['receipt']['step'] = 99
        with self.assertRaisesRegex(ValueError, '^original receipt differs$'):
            oracle.operation(*args)
        args = self.operation_fixture()
        args[0]['response']['step'] = 99
        with self.assertRaisesRegex(ValueError, '^original step response differs$'):
            oracle.operation(*args)
        args = self.operation_fixture()
        args[0]['receipt']['error'] = {}
        with self.assertRaisesRegex(ValueError, '^original receipt differs$'):
            oracle.operation(*args)

    def test_every_audit_provenance_field_is_required(self):
        values = dict(actor='hub:wrong', ticket='wrong', target='coglet:wrong', method='manage.pause',
                      step=99, before_hash='wrong', after_hash='wrong', outcome='wrong')
        for phase in range(2):
            for field, value in values.items():
                args = self.operation_fixture()
                args[3][phase][field] = value
                with self.subTest(phase=phase, field=field):
                    with self.assertRaisesRegex(ValueError, '^original receiver audit differs$'):
                        oracle.operation(*args)

    def test_semantic_controls_do_not_rely_on_duplicate_journal_or_checksum(self):
        record: dict[str, Any] = dict(events=[dict(source='coglet:test', kind='runtime.inbox', seq=1, logical_time=0,
                      payload=dict(index=0, id='d0' * 16), correlation_id='d0' * 16)], logical_time=0,
                      calls=[dict(op='log', argument=dict(level='info', fields={},
                      message=oracle.message(int(oracle.sha(oracle.model.wire.encode([1, 0]))[:16], 16))), result=0)])
        oracle.wake_and_call(record, 0, 'coglet:test')
        wrong_wake = copy.deepcopy(record)
        wrong_wake['events'][0]['payload']['id'] = '00' * 16
        oracle.rejects(lambda: oracle.wake_and_call(wrong_wake, 0, 'coglet:test'), 'real inbox wake binding differs')
        wrong_call = copy.deepcopy(record)
        wrong_call['calls'][0]['argument']['message'] = '0' * 96
        oracle.rejects(lambda: oracle.wake_and_call(wrong_call, 0, 'coglet:test'), 'original device raw host-call differs')

    def test_corruption_requires_intended_rejection(self):
        with self.assertRaisesRegex(ValueError, 'corruption accepted'):
            oracle.rejects(lambda: None, 'expected')
        with self.assertRaisesRegex(ValueError, 'wrong corruption rejection'):
            oracle.rejects(lambda: oracle.require(False, 'unrelated checksum'), 'expected')
        with self.assertRaises(KeyError):
            oracle.rejects(lambda: {}['missing'], 'expected')

    def test_intermediate_custody_cannot_be_healed_by_final_frame(self):
        saved, _, _, audit, *_ = self.operation_fixture()
        queued = copy.deepcopy(saved)
        queued['receipt'] = dict(operation_id=saved['request']['correlation_id'], state='queued', step=None, error=None)
        queued['response'] = None
        queued.pop('completed_trace')
        key = saved['request']['correlation_id']
        first = dict(state=dict(receiver=dict(operations={key: queued}, audit=audit[:1], messages={}, pending=[key])))
        last = dict(state=dict(receiver=dict(operations={key: saved}, audit=audit, messages={}, pending=[])))
        frames = [copy.deepcopy(first), copy.deepcopy(last), copy.deepcopy(last)]
        oracle.history(frames)
        mutants = (
            (lambda r: r['operations'][key]['receipt'].update(step=99), 'device terminal operation history differs'),
            (lambda r: r['audit'][0].update(before_hash='wrong'), 'device audit history differs'),
            (lambda r: r['messages'].update(foreign='wrong'), 'device message history differs'),
            (lambda r: r['operations'][key]['scope'].update(actor='hub:wrong'), 'device immutable operation history differs'),
        )
        for alter, reason in mutants:
            damaged = copy.deepcopy(frames)
            alter(damaged[1]['state']['receiver'])
            oracle.rejects(lambda: oracle.history(damaged), reason)

    @staticmethod
    def acquisition_fixture():
        # Large synthetic JSON only exercises the chunk parser, never native proof.
        import json
        records = [dict(payload='a' * 20000, step=i) for i in range(3)]
        raw = [json.dumps(record, sort_keys=True, separators=(',', ':')).encode() for record in records]
        actor, target, snapshot = 'hub:' + '11' * 32, 'coglet:test', '22' * 32
        wire = []
        for step, value in enumerate(raw):
            def req(offset, identity, correlation):
                return dict(method='manage.read', target=target, correlation_id=correlation,
                            timeout_ms=10000, params=dict(path=f'@step/{step}', offset=offset, limit=16384),
                            context=dict(actor=identity))
            denied = req(0, 'hub:' + '33' * 32, f'{0xe0 + step:02x}' * 16)
            wire.append(dict(request=denied, reply=dict(type='error', correlation_id=denied['correlation_id'],
                             error=dict(code='permission_denied', message='permission_denied', retryable=False))))
            for offset in range(0, len(value), 16384):
                request = req(offset, actor, f'{0xe4 + step:02x}' * 16)
                end = min(offset + 16384, len(value))
                wire.append(dict(request=request, reply=dict(type='reply', correlation_id=request['correlation_id'],
                    result=dict(step=2, snapshot_hash=snapshot, text=value[offset:end].decode(), next_offset=end, eof=end == len(value)))))
        return [wire, records, raw, target, actor, snapshot]

    def test_acquisition_exact_chunks_and_foreign_refusal(self):
        result = oracle.acquisition(*self.acquisition_fixture())
        self.assertEqual(result['records'], 3)
        self.assertEqual(result['chunks'], 6)
        self.assertEqual(result['foreign_actor_refusals'], 3)

    def test_acquisition_mutants_reach_exact_field_checks(self):
        for mutate, reason in (
            (lambda w: w[0]['reply'].update(result={'text': 'leak'}), 'foreign acquisition disclosed or differs'),
            (lambda w: w[1]['request']['context'].update(actor='hub:' + '00' * 32), 'record acquisition request differs'),
            (lambda w: w[1]['request']['params'].update(offset=1), 'record acquisition request differs'),
            (lambda w: w[1]['reply']['result'].update(text='wrong'), 'record acquisition reply differs'),
            (lambda w: w[1]['reply']['result'].update(snapshot_hash='00' * 32), 'record acquisition reply differs'),
            (lambda w: w[1]['reply']['result'].update(eof=True), 'record acquisition reply differs'),
        ):
            args = self.acquisition_fixture()
            mutate(args[0])
            oracle.rejects(lambda: oracle.acquisition(*args), reason)
        args = self.acquisition_fixture()
        args[0].append(copy.deepcopy(args[0][-1]))
        oracle.rejects(lambda: oracle.acquisition(*args), 'extra record acquisition exchange')
        args = self.acquisition_fixture()
        args[0].pop()
        with self.assertRaises(IndexError):
            oracle.acquisition(*args)

    def test_runner_requires_both_original_device_observers(self):
        source = (HERE / 'run_router2_publication.py').read_text()
        self.assertIn('from router2_publication_device_oracle import verify as verify_device', source)
        self.assertIn('verify_device(out / "publication" / backend)', source)
        self.assertIn('independent-device-oracles.json', source)


if __name__ == '__main__':
    unittest.main()

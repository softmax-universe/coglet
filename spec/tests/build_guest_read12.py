"""Regenerate the independent JSON Schema, inherited CDDL shapes and goldens."""
import argparse
from copy import deepcopy
import json
import re

from build_database import ROOT, U64, common, const, encode, integer, obj, ref, union

MESSAGES = ROOT / 'spec/messages'
FIXTURES = ROOT / 'spec/fixtures'
PROFILE = 'guest-read-1.2'
MAX_U64 = 2**64 - 1
INPUT_FIELDS = ('trace_id', 'coglet', 'step', 'logical_time', 'seed', 'previous',
                'engine', 'budgets', 'grants', 'events', 'boundary', 'read_context')
RECORDS = ('manifest', 'step-record', 'trace')
ROOT_RULES = ('read12-request', 'read12-host-call', 'read12-reply',
              'read12-manifest', 'read12-input', 'read12-step-record',
              'read12-boundary-record', 'read12-trace', 's02-read12-manifest',
              's02-read12-input', 's02-read12-step-record', 's02-read12-trace')


def read_json(path):
    return json.loads(path.read_text())


def array(items):
    return dict(type='array', items=items)


def keyed(keys, values):
    return dict(type='object', propertyNames=keys, additionalProperties=values,
                maxProperties=128)


def external(family, rule):
    return {'$ref': f'{family}.schema.json#/$defs/{rule}'}


def qualify(value, family):
    if isinstance(value, dict):
        return {k: family + v if k == '$ref' and v.startswith('#/') else qualify(v, family)
                for k, v in value.items()}
    if isinstance(value, list):
        return [qualify(item, family) for item in value]
    return value


def branches(value):
    return value.get('oneOf', value.get('anyOf', [value]))


def schemas():
    abi = read_json(MESSAGES / 'abi.schema.json')
    surface02 = read_json(MESSAGES / 'surface02.schema.json')
    hash_rule, hex_rule = (external('abi', name) for name in ('hash', 'hex'))
    id_rule = common('correlation-id')
    surface = common('surface-id')
    pins = dict(code_hash=hash_rule, manifest_hash=hash_rule, installed_revision=hash_rule)
    profiles = {'enum': ['surface-0.1', 'surface-0.2']}
    defs = {
        'read12-request': obj(dict(id=id_rule, surface=surface,
                                   capability=common('capability-name'), args=common('profile-map'),
                                   deadline=U64, correlation_id=id_rule)),
        'read12-host-call': union(obj(dict(op=const('read'), result=const(1))),
                                  obj(dict(op=const('read'), argument_hex=hex_rule,
                                           result=union(const(0), integer(2, 4))))),
        'read12-attempt': obj(dict(frame=hex_rule, sent_at=U64, surface_at=U64,
                                   wire_profile=profiles)),
        'read12-attempts': keyed(id_rule, ref('read12-attempt')),
        'read12-error': obj(dict(code={'enum': ['permission_denied', 'deadline_exceeded',
                                                'unavailable', 'invalid_argument']},
                                 message=const('Guest read unavailable'), retryable=const(False))),
        'read12-reply': union(obj(dict(id=id_rule, ok=const(True), snapshot=U64,
                                       value=common('profile-map'))),
                              obj(dict(id=id_rule, ok=const(False), error=ref('read12-error')))),
    }
    boundary = qualify(abi['$defs']['boundary-record'], 'abi.schema.json')
    boundary['properties']['version'] = const('1.2')
    defs['read12-boundary-record'] = boundary

    for prefix, family, base, stem, names in (
        ('read12-', 'abi', abi, '', common('capability-name')),
        ('s02-read12-', 'surface02', surface02, 's02-', external('surface02', 's02-capability-name')),
    ):
        def local_ref(name):
            return ref(prefix + name)

        defs[prefix + 'source-pin'] = obj(dict(surface=surface, epoch=integer(1, MAX_U64),
                                              revision=U64, coglet=common('coglet-id'),
                                              operations=array(names), resources=array(names)))
        defs[prefix + 'source'] = obj(dict(pin=local_ref('source-pin'), expires=U64,
                                          reads=array(names)))
        defs[prefix + 'context'] = obj(dict(profile=const(PROFILE), **pins,
                                           sources=keyed(surface, local_ref('source'))))
        defs[prefix + 'pending'] = obj(dict(raw=hex_rule, source=local_ref('source'), **pins))
        defs[prefix + 'ledger'] = obj(dict(ids=array(id_rule),
                                          pending=keyed(id_rule, local_ref('pending'))))
        for rule in RECORDS:
            value = qualify(base['$defs'][stem + rule], family + '.schema.json')
            for branch in branches(value):
                fields = branch['properties']
                fields['version'] = const('1.2')
                if rule == 'manifest':
                    extra = dict(execution_profile=const(PROFILE))
                elif rule == 'step-record':
                    fields['calls']['items'] = union(external(family, stem + 'call'),
                                                    ref('read12-host-call'))
                    extra = dict(read_context=local_ref('context'))
                else:
                    fields['records']['items'] = local_ref('step-record')
                    fields['trailing_boundary'] = union(ref('read12-boundary-record'), {'type': 'null'})
                    extra = dict(contract_profile=const('surface-0.2' if stem else 'surface-0.1'),
                                 initial_reads=local_ref('ledger'), final_reads=local_ref('ledger'),
                                 initial_read_attempts=ref('read12-attempts'),
                                 final_read_attempts=ref('read12-attempts'))
                fields.update(extra)
                branch['required'].extend(extra)
            defs[prefix + rule] = value
        step_fields = branches(defs[prefix + 'step-record'])[0]['properties']
        defs[prefix + 'input'] = obj({key: step_fields[key] for key in INPUT_FIELDS})

    defs['guest-read12'] = union(*map(ref, ROOT_RULES))
    return {'$schema': abi['$schema'],
            '$id': 'https://coglet.dev/spec/messages/guest_read12.schema.json',
            '$ref': '#/$defs/guest-read12', '$defs': defs}


def cddl():
    path = MESSAGES / 'guest_read12.cddl'
    marker = '; BEGIN generated ABI extension shapes\n'
    prefix = path.read_text().split(marker)[0]
    shapes = []
    for is_s02 in (False, True):
        module, stem = ('surface02', 's02-') if is_s02 else ('abi', '')
        source = (MESSAGES / (module + '.cddl')).read_text().splitlines()
        for rule in (*RECORDS, 'boundary-record'):
            if is_s02 and rule == 'boundary-record':
                continue
            base_rule = (stem if rule != 'boundary-record' else '') + rule
            line = next(line for line in source if line.startswith(base_rule + ' = '))
            line = stem + 'read12-' + rule + line[len(base_rule):]
            line = line.replace('"1.0"', '"1.2"')
            if rule == 'manifest':
                line = line[:-1] + ', execution_profile: "guest-read-1.2"}'
            elif rule == 'step-record':
                line = line.replace('calls: [* ' + stem + 'call]',
                                    'calls: [* (' + stem + 'call / read12-host-call)]')
                line = line.replace('record_hash: hash,',
                                    'record_hash: hash, read_context: ' + stem + 'read12-context,')
                fields = dict(re.findall(r'(\w+): (.*?)(?:, |})', line.split(' / {')[0]))
                shapes.append(stem + 'read12-input = {' +
                              ', '.join(key + ': ' + fields[key] for key in INPUT_FIELDS) + '}')
            elif rule == 'trace':
                line = line.replace('records": [* ' + stem + 'step-record]', 'records": [* ' +
                                    stem + 'read12-step-record]')
                line = line.replace('trailing_boundary": boundary-record',
                                    'trailing_boundary": read12-boundary-record')
                profile = 'surface-0.2' if is_s02 else 'surface-0.1'
                ledger = stem + 'read12-ledger'
                line = (line[:-1] + f', contract_profile: "{profile}", '
                        f'initial_reads: {ledger}, final_reads: {ledger}, '
                        'initial_read_attempts: read12-attempts, final_read_attempts: read12-attempts}')
            shapes.append(line)
    return prefix + marker + '\n'.join(shapes) + '\n'


def fixtures():
    base = read_json(FIXTURES / 'abi/cases.json')

    def original(rule):
        value = deepcopy(next(case['value'] for case in base
                              if case['type'] == rule and case['valid']))
        # These are structural fixtures. Keep binary payloads small and leave
        # authenticated record hashes and executable snapshots to runtime tests.
        for key in ('input_files', 'output_files', 'initial_files', 'blobs'):
            if key in value:
                value[key] = {}
        return value

    cases = []

    def add(name, rule, value, valid=True):
        case = dict(name=name, type=rule, valid=valid, value=value)
        if valid or name in {'request-unknown-owner', 'request-as-sequence', 'reply-as-sequence'}:
            case['cbor_hex'] = encode(value).hex()
        cases.append(case)

    def remove(value, key):
        return {k: v for k, v in value.items() if k != key}

    request_id, surface = 'a' * 32, 'surface:' + 'b' * 64
    operation = 'test.read'
    step = original('step-record')
    owner = step['coglet']
    pin = dict(surface=surface, epoch=7, revision=3, coglet=owner,
               operations=[operation], resources=['test.sensor'])
    now = step['logical_time']
    source = dict(pin=pin, expires=now + 500, reads=[operation])
    request = dict(id=request_id, surface=surface, capability=operation,
                   args={'query': 'present'}, deadline=now + 100, correlation_id='c' * 32)
    raw = encode(request).hex()
    pins = dict(code_hash=step['code_hash'], manifest_hash=step['manifest_hash'],
                installed_revision='d' * 64)
    context = dict(profile=PROFILE, **pins, sources={surface: source})
    pending = dict(raw=raw, source=source, **pins)
    ledger = dict(ids=[request_id], pending={request_id: pending})
    native = dict(type='read', body=dict(coglet=owner, capability=operation, args=request['args'],
                                        grant_epoch=pin['epoch'], deadline=1100,
                                        correlation_id=request['correlation_id']))
    attempt = dict(frame=encode(native).hex(), sent_at=now, surface_at=1000,
                   wire_profile='surface-0.2')
    attempts = {request_id: attempt}
    staged = dict(op='read', argument_hex=raw, result=0)
    rejected = dict(op='read', result=1)
    reply = dict(id=request_id, ok=True, snapshot=17, value={'present': True})
    error = dict(code='unavailable', message='Guest read unavailable', retryable=False)
    boundary = dict(original('boundary-record'), version='1.2')
    for name, rule, value in (
        ('request', 'request', request), ('source-pin', 'source-pin', pin),
        ('source', 'source', source), ('context', 'context', context),
        ('context-without-authority', 'context', dict(context, sources={})),
        ('pending', 'pending', pending), ('ledger', 'ledger', ledger),
        ('attempt', 'attempt', attempt), ('attempt-map', 'attempts', attempts),
        ('staged-call', 'host-call', staged), ('invalid-argument-call', 'host-call', rejected),
        ('permission-denied-call', 'host-call', dict(staged, result=2)),
        ('successful-reply', 'reply', reply),
        ('sanitized-reply', 'reply', dict(id=request_id, ok=False, error=error)),
        ('boundary-record', 'boundary-record', boundary),
    ):
        add(name, 'read12-' + rule, value)

    manifest = dict(original('manifest'), version='1.2', execution_profile=PROFILE,
                    required_capabilities=[operation])
    step = dict(step, version='1.2', read_context=context, calls=[*step['calls'], staged, rejected])
    trace = dict(original('trace'), version='1.2', contract_profile='surface-0.1',
                 initial_reads=ledger, final_reads=ledger, initial_read_attempts=attempts,
                 final_read_attempts=attempts, records=[step], trailing_boundary=boundary)
    inputs = {key: step[key] for key in INPUT_FIELDS}
    for rule, value in (('manifest', manifest), ('input', inputs), ('step-record', step),
                        ('trace', trace)):
        add(rule, 'read12-' + rule, value)
    aborted = dict(step, status='aborted', actions=[], timers=[], llm_requests=[], logs=[],
                   failure=dict(kind='trap', error=error))
    add('aborted-step-record', 'read12-step-record', aborted)
    # Exercise the frozen Surface02 exception in both ABI and source fields.
    s02_manifest = dict(manifest, required_capabilities=[operation, 'softmax.app.find'])
    s02_pin = dict(pin, operations=['softmax.app.find', operation])
    s02_context = dict(context, sources={surface: dict(source, pin=s02_pin)})
    s02_input = dict(inputs, grants=[operation, 'softmax.app.find'], read_context=s02_context)
    s02_step = dict(step, grants=s02_input['grants'], read_context=s02_context)
    s02_trace = dict(trace, contract_profile='surface-0.2', records=[s02_step])
    for rule, value in (('manifest', s02_manifest), ('input', s02_input),
                        ('step-record', s02_step), ('trace', s02_trace)):
        add('surface02-' + rule, 's02-read12-' + rule, value)

    for name, rule, value in (
        ('request-unknown-owner', 'read12-request', dict(request, coglet=owner)),
        ('request-as-sequence', 'read12-request', list(request.values())),
        ('request-nonmap-args', 'read12-request', dict(request, args=[])),
        ('request-invalid-capability', 'read12-request', dict(request, capability='test.read.extra')),
        ('source-as-sequence', 'read12-source', list(source.values())),
        ('context-missing-installed-pin', 'read12-context', remove(context, 'installed_revision')),
        ('context-invalid-source-key', 'read12-context', dict(context, sources={'surface': source})),
        ('surface02-source-invalid-operations', 's02-read12-source-pin',
         dict(pin, operations=['test.read.extra'])),
        ('surface02-source-invalid-resources', 's02-read12-source-pin',
         dict(pin, resources=['test.read.extra'])),
        ('pending-unknown-key', 'read12-pending', dict(pending, revoked=True)),
        ('pending-uppercase-hex', 'read12-pending', dict(pending, raw='AA')),
        ('ledger-invalid-pending-key', 'read12-ledger', dict(ledger, pending={'short': pending})),
        ('attempt-unknown-key', 'read12-attempt', dict(attempt, request=request)),
        ('attempt-noncanonical-hex', 'read12-attempt', dict(attempt, frame='AA')),
        ('attempt-missing-clock', 'read12-attempt', remove(attempt, 'surface_at')),
        ('attempt-invalid-profile', 'read12-attempt', dict(attempt, wire_profile='surface-0.3')),
        ('staged-call-missing-bytes', 'read12-host-call', dict(op='read', result=0)),
        ('invalid-argument-call-with-bytes', 'read12-host-call', dict(staged, result=1)),
        ('call-return-out-of-range', 'read12-host-call', dict(staged, result=5)),
        ('reply-unknown-key', 'read12-reply', dict(reply, args={})),
        ('reply-unsafe-error-message', 'read12-reply',
         dict(id=request_id, ok=False, error=dict(error, message='private value'))),
        ('reply-error-details', 'read12-reply',
         dict(id=request_id, ok=False, error=dict(error, details={'private': True}))),
        ('reply-as-sequence', 'read12-reply', list(reply.values())),
        ('manifest-missing-execution-profile', 'read12-manifest', remove(manifest, 'execution_profile')),
        ('manifest-database-field', 'read12-manifest', dict(manifest, database={})),
        ('base-manifest-disallows-surface02-name', 'read12-manifest', s02_manifest),
        ('surface02-manifest-invalid-capability', 's02-read12-manifest',
         dict(s02_manifest, required_capabilities=['test.read.extra'])),
        ('surface02-input-invalid-capability', 's02-read12-input',
         dict(s02_input, grants=['test.read.extra'])),
        ('input-unknown-key', 'read12-input', dict(inputs, calls=[])),
        ('input-missing-context', 'read12-input', remove(inputs, 'read_context')),
        ('step-invalid-read-call', 'read12-step-record', dict(step, calls=[dict(staged, result=1)])),
        ('boundary-unknown-key', 'read12-boundary-record', dict(boundary, read_context=context)),
        ('trace-wrong-profile', 's02-read12-trace', dict(s02_trace, contract_profile='surface-0.1')),
        ('trace-frozen-step', 'read12-trace', dict(trace, records=[original('step-record')])),
        ('trace-frozen-boundary', 'read12-trace', dict(trace, trailing_boundary=original('boundary-record'))),
        ('frozen-manifest-rejects-extension', 'manifest', manifest),
        ('surface02-frozen-step-rejects-extension', 's02-step-record', s02_step),
        ('frozen-trace-rejects-private-header', 'trace', trace),
    ):
        add(name, rule, value, False)
    add('base-context-disallows-surface02-name', 'read12-context', s02_context, False)
    for key in ('contract_profile', 'initial_reads', 'final_reads',
                'initial_read_attempts', 'final_read_attempts'):
        add('trace-missing-' + key, 'read12-trace', remove(trace, key), False)
    return cases


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    outputs = {
        MESSAGES / 'guest_read12.cddl': cddl(),
        MESSAGES / 'guest_read12.schema.json': json.dumps(schemas(), indent=2) + '\n',
        FIXTURES / 'guest_read12/cases.json': json.dumps(fixtures(), separators=(',', ':')) + '\n',
    }
    for path, content in outputs.items():
        if args.check:
            if path.read_text() != content:
                raise SystemExit(f'stale: {path.relative_to(ROOT)}')
        else:
            path.write_text(content)


if __name__ == '__main__':
    main()

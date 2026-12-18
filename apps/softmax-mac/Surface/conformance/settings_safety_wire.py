#!/usr/bin/env python3
"""Settings/safety conformance over the real SDK peer; same native/mock oracle.

The optional UI witness rendezvous is an independent XCUI assertion, not a
replacement adapter or source of successful wire outcomes. Private action input
is deliberately kept separate from no-observation evidence.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import time
import uuid
from common_wire import Peer, require, check_page

HERE = Path(__file__).resolve().parent


def atomic_json(path, value):
    temporary = path.with_suffix('.pending')
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(descriptor, 'w') as output:
        json.dump(value, output)
    temporary.replace(path)


def body(frame):
    return frame.get('body', {})


def payload(frame):
    return body(frame).get('payload', {})


class SettingsSafety:
    def __init__(self, peer, evidence, witness=False):
        self.peer, self.evidence, self.witness = peer, evidence, witness
        self.steps, self.canaries = [], []

    def action(self, operation, args, error=None):
        identity, mark = uuid.uuid4().hex, len(self.peer.frames)
        self.peer.send(dict(kind='act', operation='softmax.app.' + operation, args=args, id=identity))
        terminal = self.peer.terminal(identity, mark)
        receipt = body(terminal) if terminal['type'] == 'accept' else payload(terminal)
        if error is None:
            require(terminal['type'] == 'event' and receipt['status'] == 'succeeded', 'action did not succeed')
            require(receipt['result'] == {}, 'nonempty action result')
        else:
            require(receipt.get('accepted') is False or receipt.get('status') == 'failed', 'action was not refused')
            failure = receipt['error']
            require(set(failure) == {'code', 'message', 'retryable'} and failure['code'] == error
                    and failure['retryable'] is False and failure['message'] in (error, 'operation refused'), 'nonconstant refusal')
        self.steps.append(dict(operation=operation, status='passed', expected_error=error))
        return identity, mark

    def state(self):
        return self.peer.read('softmax.app.state', {})

    def controls(self, window):
        rows, seen, cursors, after, revision = [], set(), set(), None, None
        for _ in range(64):
            page = self.peer.read('softmax.app.controls', dict(window=window, after=after, revision=revision, limit=128))
            revision, after = check_page(page, window, 128, revision, seen, cursors)
            rows.extend(page['controls'])
            if after is None:
                return rows
        raise AssertionError('controls did not terminate')

    def mounted(self, window, identity):
        for _ in range(12):
            rows = self.controls(window)
            found = next((r for r in rows if r['id'] == identity and r['visible'] is True), None)
            if found:
                return found
            self.peer.receive(.1)
        raise AssertionError('native target never mounted')

    def navigate(self, route, target):
        self.action('navigate', dict(window='settings', route=route))
        return self.mounted('settings', target)

    def changed(self, mark, window, control, value):
        event = self.peer.wait(lambda fs: next((f for f in fs[mark:] if f.get('type') == 'event'
            and body(f).get('kind') == 'softmax.app.control_changed'
            and payload(f).get('window') == window and payload(f).get('control') == control), None))
        require(payload(event)['value'] == value, 'event projection mismatch')

    def checkpoint(self, name, value):
        if not self.witness:
            return
        # Only safe expected UI values; never write canaries or actions here.
        atomic_json(self.evidence / ('ui-witness-' + name + '.json'), dict(name=name, value=value))
        deadline = time.monotonic() + 12
        ack = self.evidence / ('ui-witness-ack-' + name)
        while not ack.exists():
            require(time.monotonic() < deadline, 'independent UI witness did not acknowledge')
            self.peer.receive(.05)
        require(ack.read_text() == name, 'wrong UI witness acknowledgement')

    def start(self):
        self.peer.wait(lambda fs: any(f.get('type') == 'grants' for f in fs))
        self.action('open_window', dict(window='settings'))
        self.mounted('settings', 'floatingOrbToggle')

    def settings(self):
        values = [('appearance', 'general', 'settings.general.appearance', 'Dark', 'selection'),
                  ('text_size', 'general', 'settings.general.text_size', 'large', 'selection'),
                  ('floating_orb', 'general', 'floatingOrbToggle', False, 'boolean'),
                  ('talk_mode', 'hotkey', 'settings.hotkey.toggle_mode', 'toggle', 'boolean'),
                  ('sound_cues', 'hotkey', 'settings.audio.sound_cues', False, 'boolean')]
        for key, route, control, value, kind in values:
            self.navigate(route, control)
            current = self.state()['settings'][key]
            if current == value:
                alternate = {'appearance': 'Light', 'text_size': 'largest',
                             'floating_orb': True, 'talk_mode': 'hold', 'sound_cues': True}[key]
                _, alternate_mark = self.action('set_setting', dict(key=key, value=alternate))
                # Terminal action receipts may precede SwiftUI onChange. Consume
                # the reset publication before the target action establishes its
                # event watermark; never mistake the reset for the target event.
                alternate_projection = (alternate == 'toggle') if key == 'talk_mode' else alternate
                self.changed(alternate_mark, 'settings', control, dict(kind=kind, value=alternate_projection))
                require(self.state()['settings'][key] == alternate, 'Settings reset readback differs')
            _, mark = self.action('set_setting', dict(key=key, value=value))
            projected = (value == 'toggle') if key == 'talk_mode' else value
            self.changed(mark, 'settings', control, dict(kind=kind, value=projected))
            require(self.state()['settings'][key] == value, 'Settings readback differs')
        self.checkpoint('sound_cues', False)
        self.action('set_setting', dict(key='launch_at_login', value=True), 'permission_denied')
        self.action('set_setting', dict(key='hotkey', value=dict(key_code=61, modifiers=[])), 'unavailable')
        settings = self.state()['settings']
        require(set(settings) == {'appearance', 'text_size', 'floating_orb', 'talk_mode', 'sound_cues', 'launch_at_login', 'hotkey'},
                'Settings read inventory incomplete')

    def negatives(self, sensitive_resource):
        grants = [f for f in self.peer.frames if f.get('type') == 'grants']
        resources = {r for f in grants for e in body(f)['entries'] for r in e['resources']}
        require(('softmax.app_sensitive_control' in resources) is sensitive_resource, 'sensitive authority inferred')
        protected = {
            'general': ['settings.general.login_toggle'],
            'privacy': ['settings.privacy.microphone_settings', 'settings.permissions.grant_all',
                            'settings.connectedapps.macos.input_monitoring_settings',
                            'settings.connectedapps.macos.accessibility_settings'],
        }
        for route, controls in protected.items():
            for control in controls:
                row = self.navigate(route, control)
                require(row['sensitive'] is True, 'protected target is ordinary')
                args = dict(window='settings', control=control, verb='press')
                if control.endswith('.login_toggle'):
                    require(row['role'] == 'toggle', 'login mutation is not a toggle')
                    args.update(verb='toggle', value=True)
                self.action('invoke', args, 'permission_denied')
                self.action('invoke_sensitive', args, 'unavailable' if sensitive_resource else 'permission_denied')
            if route == 'general':
                approval = next((row for row in self.controls('settings')
                                 if row['id'] == 'settings.general.login_settings'), None)
                if approval is not None:
                    require(approval['sensitive'] is True, 'approval handoff is ordinary')
                    args = dict(window='settings', control=approval['id'], verb='press')
                    self.action('invoke', args, 'permission_denied')
                    self.action('invoke_sensitive', args, 'unavailable' if sensitive_resource else 'permission_denied')
        disclosure = 'settings.connections.runtime_diagnostics'
        self.navigate('connectedapps', disclosure)
        require(not any(row['id'] == 'restartRuntime' for row in self.controls('settings')),
                'collapsed diagnostics exposed restart')
        self.action('invoke', dict(window='settings', control=disclosure, verb='toggle', value=True))
        require(self.mounted('settings', 'restartRuntime')['sensitive'], 'restart is ordinary')
        args = dict(window='settings', control='restartRuntime', verb='press')
        self.action('invoke', args, 'permission_denied')
        self.action('invoke_sensitive', args, 'unavailable' if sensitive_resource else 'permission_denied')
        self.navigate('general', 'floatingOrbToggle')
        self.action('invoke_sensitive', dict(window='settings', control='floatingOrbToggle', verb='toggle', value=True), 'permission_denied')

    def secrets(self):
        self.navigate('connectedapps', 'settings.hub.pair')
        self.action('invoke', dict(window='settings', control='settings.hub.pair', verb='press'), 'permission_denied')
        self.action('invoke_sensitive', dict(window='settings', control='settings.hub.pair', verb='press'))
        row = self.mounted('hub_pairing', 'settings.hub.pairing.code')
        require(row['value'] == {'kind': 'redacted'} and row['sensitive'] is True, 'empty secret is not redacted')
        # Distinct canaries never go in expected values or observation evidence.
        self.canaries = ['SECRET_FIELD_' + uuid.uuid4().hex, 'SECRET_EDIT_' + uuid.uuid4().hex]
        for index, text in enumerate(['', *self.canaries, '']):
            args = dict(window='hub_pairing', control='settings.hub.pairing.code', verb='type_text', value=text)
            _, mark = self.action('invoke_sensitive', args)
            self.changed(mark, 'hub_pairing', args['control'], {'kind': 'redacted'})
            row = self.mounted('hub_pairing', args['control'])
            require(row['value'] == {'kind': 'redacted'}, 'secure edit exposed information')
            self.action('set_focus', dict(window='hub_pairing', control=args['control']))
            self.state()
            if self.witness:
                name = 'secure_input_' + str(index)
                # Expected secret input is private, mode0600 and NEVER attached.
                atomic_json(self.evidence.parent / 'secure-input-expected.json', dict(name=name, value=text))
                self.checkpoint(name, True)
        self.action('invoke', dict(window='hub_pairing', control='settings.hub.pairing.cancel', verb='press'))
        self.state()

    def verify_observations(self, additional=()):
        canaries = [*self.canaries, *additional]
        # Frames are actual SDK-decoded wire bytes; command/action inputs are private
        # audit data, intentionally not part of this no-observation assertion.
        for frame in self.peer.frames:
            text = json.dumps(frame, sort_keys=True)
            require(not any(c in text for c in canaries), 'secret in decoded observation')
        require(not any(c.encode() in self.peer.raw for c in canaries), 'secret in raw wire output')
        self.steps.append(dict(operation='observation_redaction', status='passed', expected_error=None))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--peer', type=Path, required=True)
    parser.add_argument('--socket', type=Path, required=True)
    parser.add_argument('--evidence', type=Path, required=True)
    parser.add_argument('--case', choices=['settings', 'without_capability', 'with_capability', 'secrets', 'credentials'], required=True)
    parser.add_argument('--ui-witness', action='store_true')
    args = parser.parse_args()
    signal.signal(signal.SIGTERM, lambda *_: (_ for _ in ()).throw(SystemExit(143)))
    args.evidence.mkdir(parents=True, exist_ok=False)
    sensitive = args.case in ('with_capability', 'secrets')
    peer = Peer(args.peer.resolve(), args.socket, args.evidence, profile='settings_safety', sensitive_resource=sensitive)
    suite = SettingsSafety(peer, args.evidence, args.ui_witness)
    try:
        suite.start()
        if args.case == 'settings':
            suite.settings()
        elif args.case in ('with_capability', 'without_capability'):
            suite.negatives(sensitive)
        elif args.case == 'secrets':
            suite.secrets()
        else:
            # Fixture injects through real HubAccount/HubConnection, never Keychain.
            credentials = json.loads((args.evidence.parent / 'credentials.json').read_text())
            suite.canaries = list(credentials.values())
            suite.state(); suite.controls('settings')
            suite.navigate('connectedapps', 'settings.hub.device_identity')
            suite.state(); suite.controls('settings')
        peer.close()
        suite.verify_observations()
        report = dict(name='softmax_app_settings_safety_common_wire', case=args.case,
                      status='passed', steps=suite.steps,
                      runner_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest())
        (args.evidence / 'result.json').write_text(json.dumps(report, indent=2) + '\n')
    finally:
        # Never persist secret action arguments in this suite's public evidence.
        # Raw private inputs remain subject to SDK action-ledger retention policy.
        for command in peer.commands:
            if command.get('operation') == 'softmax.app.invoke_sensitive' and command.get('args', {}).get('verb') == 'type_text':
                command['args']['value'] = '<private action input omitted>'
        peer.finish()


if __name__ == '__main__':
    main()

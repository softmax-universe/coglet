#!/usr/bin/env python3
"""Settings/safety behavioral endpoint, not native UI or Keychain qualification."""
import argparse
from copy import deepcopy
import os
from pathlib import Path
import time
from behavioral_mock import BehavioralMock, CATALOG_PIN, HERE, IDENTITY, OWNER
from coglet_surface.catalog import TrustedExtensionCatalog
from coglet_surface.surface import Operation, Rejection, Surface
from coglet_surface.transport import UnixListener, serve

OPERATIONS = tuple('softmax.app.' + n for n in (
    'state', 'controls', 'navigate', 'open_window', 'close_window', 'set_focus',
    'view_changed', 'window_changed', 'focus_changed', 'control_changed', 'invoke', 'invoke_sensitive', 'set_setting'))
SETTINGS = {
    'appearance': ('general', 'settings.general.appearance', 'selection'),
    'text_size': ('general', 'settings.general.text_size', 'selection'),
    'floating_orb': ('general', 'floatingOrbToggle', 'boolean'),
    'talk_mode': ('hotkey', 'settings.hotkey.toggle_mode', 'boolean'),
    'sound_cues': ('hotkey', 'settings.audio.sound_cues', 'boolean'),
}
PROTECTED = {
    'general': ['settings.general.login_toggle'],
    'privacy': ['settings.privacy.microphone_settings', 'settings.permissions.grant_all',
                    'settings.connectedapps.macos.input_monitoring_settings',
                    'settings.connectedapps.macos.accessibility_settings'],
    'connectedapps': ['settings.hub.pair'],
}


class SettingsSafetyMock(BehavioralMock):
    def __init__(self):
        super().__init__()
        self.settings = super().state()['settings']
        self.pairing = False
        self.diagnostics = False
        self.secret = ''

    def install(self, surface):
        self.surface = surface
        for name in sorted(OPERATIONS):
            binding = surface.catalog[name]
            surface.register(Operation(name, binding['entry'], binding['direction'], binding['input'],
                binding.get('output'), tuple(binding['resources']),
                lambda args, ctx, n=name: self.prepare(n, args),
                lambda args, ctx, n=name: self.execute(n, args, ctx)))

    def state(self):
        state = super().state()
        state['settings'] = deepcopy(self.settings)
        for window in state['windows']:
            if window['window'] == 'hub_pairing':
                window.update(open=self.pairing, route='code' if self.pairing else None)
        return state

    @staticmethod
    def row(identity, window='settings', role='button', sensitive=False, value=None):
        return dict(id=identity, parent=None, window=window, role=role, label='Product constant',
                    value={'kind': 'redacted'} if sensitive else (value or {'kind': 'none'}),
                    visible=True, enabled=True, sensitive=sensitive)

    def controls(self):
        if not self.opened:
            return []
        rows = [self.row('settings.search', role='text_field', value={'kind': 'text', 'value': ''})]
        for key, (route, identity, kind) in SETTINGS.items():
            if route == self.route:
                value = self.settings[key] == 'toggle' if key == 'talk_mode' else self.settings[key]
                rows.append(self.row(identity, role='toggle' if kind == 'boolean' else 'picker', value=dict(kind=kind, value=value)))
        rows.extend(self.row(identity, role='toggle' if identity.endswith('.login_toggle') else 'button',
                             sensitive=True) for identity in PROTECTED.get(self.route, []))
        if self.route == 'connectedapps':
            rows.append(self.row('settings.connections.runtime_diagnostics', role='disclosure',
                                 value=dict(kind='boolean', value=self.diagnostics)))
            if self.diagnostics:
                rows.append(self.row('restartRuntime', sensitive=True))
        return rows

    def pairing_controls(self):
        if not self.pairing:
            return []
        return [self.row('settings.hub.pairing.code', 'hub_pairing', 'secure_field', True),
                self.row('settings.hub.pairing.cancel', 'hub_pairing')]

    def prepare(self, name, args):
        op = name.rsplit('.', 1)[-1]
        if op == 'controls' and args['window'] == 'hub_pairing':
            if args['after'] is not None:
                raise Rejection('conflict', 'conflict')
            return
        if op in ('invoke', 'invoke_sensitive', 'set_setting'):
            if op == 'set_setting':
                key = args['key']
                if key == 'launch_at_login':
                    raise Rejection('permission_denied', 'permission_denied')
                if key == 'hotkey':
                    raise Rejection('unavailable', 'unavailable')
                if key not in SETTINGS or not self.opened or self.route != SETTINGS[key][0] or self.pairing:
                    raise Rejection('unavailable', 'unavailable')
                return
            rows = self.pairing_controls() if args['window'] == 'hub_pairing' else self.controls()
            row = next((r for r in rows if r['id'] == args['control'] and r['window'] == args['window']), None)
            if row is None:
                raise Rejection('unavailable', 'unavailable')
            if row['sensitive'] is not (op == 'invoke_sensitive'):
                raise Rejection('permission_denied', 'permission_denied')
            if row['sensitive'] and args['control'] not in ('settings.hub.pair', 'settings.hub.pairing.code'):
                raise Rejection('unavailable', 'unavailable')
            verbs = {'settings.connections.runtime_diagnostics': 'toggle', 'settings.hub.pair': 'press', 'settings.hub.pairing.code': 'type_text',
                     'settings.hub.pairing.cancel': 'press'}
            if args.get('verb') != verbs.get(args['control']):
                raise Rejection('unavailable', 'unavailable')
            return
        if op == 'navigate' and args.get('route') in (*PROTECTED, 'hotkey'):
            if not self.opened or self.pairing:
                raise Rejection('unavailable', 'unavailable')
            return
        if op == 'set_focus' and args.get('control') == 'settings.hub.pairing.code' and self.pairing:
            return
        return super().prepare(name, args)

    def execute(self, name, args, context):
        op = name.rsplit('.', 1)[-1]
        if op == 'controls' and args['window'] == 'hub_pairing':
            self.prepare(name, args)
            return dict(revision=self.revision, window='hub_pairing', controls=self.pairing_controls(), next=None)
        if op not in ('invoke', 'invoke_sensitive', 'set_setting'):
            old_route = self.route
            result = super().execute(name, args, context)
            if op == 'close_window' or self.route != old_route:
                self.diagnostics = False
            return result
        self.prepare(name, args)
        self.revision += 1
        if op == 'set_setting':
            key, value = args['key'], args['value']
            changed = self.settings[key] != value
            self.settings[key] = value
            if changed:
                _, control, kind = SETTINGS[key]
                self._event('control_changed', dict(window='settings', control=control,
                    value=dict(kind=kind, value=value == 'toggle' if key == 'talk_mode' else value)), context)
        elif args['control'] == 'settings.connections.runtime_diagnostics':
            self.diagnostics = args['value']
            self._event('control_changed', dict(window='settings', control=args['control'],
                value=dict(kind='boolean', value=self.diagnostics)), context)
        elif args['control'] == 'settings.hub.pair':
            self.pairing = True
            self._event('window_changed', dict(window='hub_pairing', open=True, route='code'), context)
        elif args['control'] == 'settings.hub.pairing.code':
            self.secret = args['value']
            self._event('control_changed', dict(window='hub_pairing', control=args['control'], value={'kind': 'redacted'}), context)
        elif args['control'] == 'settings.hub.pairing.cancel':
            self.secret, self.pairing = '', False
            self._event('window_changed', dict(window='hub_pairing', open=False, route=None), context)
        return {}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--sensitive-resource', action='store_true')
    args = parser.parse_args()
    with UnixListener(args.directory / 's.sock', runtime_uid=os.getuid()) as listener:
        model = SettingsSafetyMock()
        catalog = TrustedExtensionCatalog((HERE.parent / 'catalog.v1.json').read_bytes(), CATALOG_PIN,
                                          contract_profile='surface-0.2')
        surface = Surface(IDENTITY, {OWNER}, args.directory / 'ledger.sqlite3', create=True,
            clock=lambda: time.monotonic_ns() // 1000, stop=model.stop, contract_profile='surface-0.2', trusted_catalog=catalog)
        try:
            model.install(surface)
            resources = ['softmax.app_control'] + (['softmax.app_sensitive_control'] if args.sensitive_resource else [])
            print(listener.path, flush=True)
            with listener.accept() as peer:
                try:
                    serve(surface, peer.fileno(), peer.fileno(), configured=lambda: surface.grant([
                        dict(coglet=OWNER, operations=list(OPERATIONS), resources=resources, expires=surface.now() + 60_000_000)]))
                except (BrokenPipeError, ConnectionResetError):
                    # A final health write can race the driver's clean disconnect.
                    # The independently checked peer exit/result establishes case
                    # success; disconnect alone never produces a passing report.
                    surface.disconnect()
        finally:
            surface.close()


if __name__ == '__main__':
    main()

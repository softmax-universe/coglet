#!/usr/bin/env python3
"""Ordinary-control behavioral endpoint; no native UI qualification claim."""
import argparse
from copy import deepcopy
import os
from pathlib import Path
import time
from behavioral_mock import (BehavioralMock, CATALOG_PIN, HERE, IDENTITY, OWNER,
    OPERATIONS, Operation, Rejection, Surface, TrustedExtensionCatalog, UnixListener, serve)


class ControlsMock(BehavioralMock):
    operations = OPERATIONS + ('softmax.app.invoke', 'softmax.app.control_changed')

    def __init__(self):
        super().__init__()
        self.values = {
            'settings.search': dict(kind='text', value=''),
            'settings.general.appearance': dict(kind='selection', value='System'),
            'settings.audio.sound_cues': dict(kind='boolean', value=True)}
        self.routes = {'settings.search': None, 'settings.general.appearance': 'general',
                       'settings.audio.sound_cues': 'hotkey', 'settings.tab.voice': None}
        self.verbs = {'settings.search': 'type_text', 'settings.general.appearance': 'select',
                      'settings.audio.sound_cues': 'toggle', 'settings.tab.voice': 'press'}

    def install(self, surface):
        self.surface = surface
        for name in sorted(self.operations):
            binding = surface.catalog[name]
            surface.register(Operation(name, binding['entry'], binding['direction'],
                binding['input'], binding.get('output'), tuple(binding['resources']),
                lambda args, ctx, n=name: self.prepare(n, args),
                lambda args, ctx, n=name: self.execute(n, args, ctx)))

    def controls(self):
        if not self.opened:
            return []
        roles = {'type_text': 'text_field', 'toggle': 'toggle', 'select': 'picker', 'press': 'button'}
        return [dict(id=key, parent=None, window='settings', role=roles[verb], label=key,
            value=deepcopy(self.values.get(key, dict(kind='none'))),
            enabled=True, visible=self.routes[key] in (None, self.route), sensitive=False)
            for key, verb in sorted(self.verbs.items())]

    def prepare(self, name, args):
        super().prepare(name, args)
        if name != 'softmax.app.invoke':
            return
        key = args['control']
        if key not in self.verbs or self.routes[key] not in (None, self.route):
            raise Rejection('unavailable', 'control not available')
        if args['verb'] != self.verbs[key]:
            raise Rejection('unavailable', 'verb not supported')
        if key == 'settings.general.appearance' and args['value'] not in ('System', 'Light', 'Dark'):
            raise Rejection('unavailable', 'selection not supported')

    def state(self):
        state = super().state()
        state['settings']['appearance'] = self.values['settings.general.appearance']['value']
        state['settings']['sound_cues'] = self.values['settings.audio.sound_cues']['value']
        return state

    def execute(self, name, args, context):
        if name != 'softmax.app.invoke':
            return super().execute(name, args, context)
        self.prepare(name, args)
        key = args['control']
        if key == 'settings.tab.voice':
            return super().execute('softmax.app.navigate', dict(window='settings', route='hotkey'), context)
        original = self.values[key]
        value = dict(kind=original['kind'], value=args['value'])
        if value != original:
            self.values[key] = value
            self.revision += 1
            self._event('control_changed', dict(window='settings', control=key, value=value), context)
        return {}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    args = parser.parse_args()
    model = ControlsMock()
    trusted = TrustedExtensionCatalog((HERE.parent / 'catalog.v1.json').read_bytes(),
                                     CATALOG_PIN, contract_profile='surface-0.2')
    with UnixListener(args.directory / 's.sock', runtime_uid=os.getuid()) as listener:
        surface = Surface(IDENTITY, {OWNER}, args.directory / 'ledger.sqlite3', create=True,
            clock=lambda: time.monotonic_ns() // 1000, stop=model.stop,
            contract_profile='surface-0.2', trusted_catalog=trusted)
        try:
            model.install(surface)
            print(listener.path, flush=True)
            with listener.accept() as peer:
                serve(surface, peer.fileno(), peer.fileno(), configured=lambda: surface.grant([
                    dict(coglet=OWNER, operations=list(model.operations), resources=['softmax.app_control'],
                         expires=surface.now() + 60_000_000)]))
        finally:
            surface.close()


if __name__ == '__main__':
    main()

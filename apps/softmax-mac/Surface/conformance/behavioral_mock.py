#!/usr/bin/env python3
"""Product-local, no-native-coverage views/focus mock using the real Surface SDK.

Run with --directory pointing at an existing private 0700 directory. Stdout is
only the listening Unix socket path. The SDK authenticates the connecting UID.
"""
import argparse
from copy import deepcopy
import os
from pathlib import Path
import sys
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
sys.path.insert(0, str(ROOT / 'sdk/surface-python'))
from coglet_surface.catalog import TrustedExtensionCatalog
from coglet_surface.surface import Operation, Rejection, Surface
from coglet_surface.transport import UnixListener, serve

CATALOG_PIN = 'c8f4f18356dabc47996b520fff2d8a3190de2fb61fd02fea227b1f31cfdd4e5f'
IDENTITY = 'surface:' + 'a' * 64
OWNER = 'coglet:' + 'b' * 64
OPERATIONS = tuple('softmax.app.' + n for n in (
    'focus_changed', 'view_changed', 'window_changed', 'state', 'controls',
    'close_window', 'navigate', 'open_window', 'set_focus'))
WINDOWS = ('main', 'menu_bar', 'settings', 'onboarding', 'face', 'chat', 'orb',
           'hud', 'command_palette', 'about', 'keyboard_shortcuts', 'hub_pairing',
           'sign_out_confirmation', 'quit_confirmation')


class BehavioralMock:
    """Finite semantic model: only Settings is implemented; no native claims."""
    def __init__(self):
        self.surface = None
        self.revision = 1
        self.opened = False
        self.route = 'general'
        self.focus = None

    def stop(self):
        # No hardware or pending asynchronous effects. SDK initialization and
        # revocation must not silently rewrite the semantic window model.
        pass

    def install(self, surface):
        self.surface = surface
        for name in sorted(OPERATIONS):
            binding = surface.catalog[name]
            surface.register(Operation(name, binding['entry'], binding['direction'],
                binding['input'], binding.get('output'), tuple(binding['resources']),
                lambda args, ctx, n=name: self.prepare(n, args),
                lambda args, ctx, n=name: self.execute(n, args, ctx)))

    def controls(self):
        if not self.opened:
            return []
        return [dict(id=identifier, parent=None, window='settings', role=role,
                     label=label, value=value, enabled=True, visible=True, sensitive=False)
                for identifier, role, label, value in (
                    ('settings.search', 'text_field', 'Search settings', {'kind': 'text', 'value': ''}),
                    ('settings.mock.action', 'button', 'Mock action', {'kind': 'none'}),
                    ('settings.mock.third', 'button', 'Mock third', {'kind': 'none'}))]

    def _offset(self, args):
        if args['after'] is None:
            return 0
        if args['revision'] != self.revision:
            raise Rejection('conflict', 'stale controls revision')
        # Bounded stateless cursors bind both revision and window. No growing
        # token cache and no acceptance of cross-window or malformed cursors.
        for offset in range(1, len(self.controls())):
            if args['after'] == self._cursor(args['window'], offset):
                return offset
        raise Rejection('conflict', 'unknown controls cursor')

    def _cursor(self, window, offset):
        return f'{self.revision}:{window}:{offset}'

    def prepare(self, name, args):
        """Validate availability without mutating state or emitting observations."""
        op = name.rsplit('.', 1)[-1]
        if op == 'state':
            return
        if op == 'controls':
            self._offset(args)
            return
        if args.get('window') != 'settings':
            raise Rejection('unavailable', 'mock implements only the Settings window')
        if op == 'open_window':
            return
        if not self.opened:
            raise Rejection('unavailable', 'Settings is closed')
        if op == 'navigate' and args['route'] not in ('general', 'hotkey'):
            raise Rejection('unavailable', 'mock route not implemented')
        if op == 'set_focus' and args['control'] != 'settings.search':
            raise Rejection('unavailable', 'control is unavailable or not focusable')

    def state(self):
        return dict(revision=self.revision,
            windows=[dict(window=w, open=self.opened if w == 'settings' else False,
                          route=self.route if w == 'settings' and self.opened else None)
                     for w in WINDOWS],
            focus=deepcopy(self.focus),
            settings=dict(appearance='System', text_size='standard', floating_orb=False,
                          talk_mode='hold', sound_cues=True,
                          hotkey=dict(key_code=49, modifiers=['option']), launch_at_login='unavailable'),
            ptt=dict(state='offline', visible=False, elapsed_ms=0, level=0),
            hud=dict(state='offline', visible=False, elapsed_ms=0, level=0),
            hub='offline', face=dict(visible=False, mode='full', expression='neutral', status='idle'))

    def _event(self, suffix, payload, context):
        assert self.surface is not None, 'install the model before executing actions'
        self.surface.event(context.coglet, 'softmax.app.' + suffix,
                           dict(revision=self.revision, **payload), epoch=context.epoch)

    def execute(self, name, args, context):
        op = name.rsplit('.', 1)[-1]
        if op == 'state':
            return self.state()
        if op == 'controls':
            start = self._offset(args)
            controls = self.controls() if args['window'] == 'settings' else []
            end = min(len(controls), start + args['limit'])
            return dict(revision=self.revision, window=args['window'],
                        controls=controls[start:end],
                        next=self._cursor(args['window'], end) if end < len(controls) else None)
        # execute is also safe for direct model use; SDK already called prepare.
        self.prepare(name, args)
        if op == 'open_window' and not self.opened:
            self.opened, self.route = True, 'general'
            self.revision += 1
            self._event('window_changed', dict(window='settings', open=True, route=self.route), context)
        elif op == 'navigate' and args['route'] != self.route:
            self.route = args['route']
            self.revision += 1
            self._event('view_changed', dict(window='settings', route=self.route), context)
        elif op == 'set_focus' and self.focus != args:
            self.focus = deepcopy(args)
            self.revision += 1
            self._event('focus_changed', self.focus, context)
        elif op == 'close_window':
            had_focus = self.focus is not None
            self.opened, self.focus = False, None
            self.revision += 1
            self._event('window_changed', dict(window='settings', open=False, route=None), context)
            if had_focus:
                self._event('focus_changed', dict(window='settings', control=None), context)
        return {}


def make_surface(directory, *, clock=None):
    model = BehavioralMock()
    trusted = TrustedExtensionCatalog((HERE.parent / 'catalog.v1.json').read_bytes(),
                                     CATALOG_PIN, contract_profile='surface-0.2')
    surface = Surface(IDENTITY, {OWNER}, Path(directory) / 'ledger.sqlite3', create=True,
                      clock=clock, stop=model.stop, contract_profile='surface-0.2',
                      trusted_catalog=trusted)
    try:
        model.install(surface)
    except BaseException:
        surface.close()
        raise
    return surface, model


def grant(surface):
    surface.grant([dict(coglet=OWNER, operations=list(OPERATIONS),
                        resources=['softmax.app_control'], expires=surface.now() + 60_000_000)])


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    args = parser.parse_args(argv)
    # Validate directory privacy before creating the ledger; never mkdir/chmod a
    # caller's directory or unlink a pre-existing socket.
    with UnixListener(args.directory / 's.sock', runtime_uid=os.getuid()) as listener:
        surface, _ = make_surface(args.directory, clock=lambda: time.monotonic_ns() // 1000)
        try:
            print(listener.path, flush=True)
            with listener.accept() as peer:
                serve(surface, peer.fileno(), peer.fileno(), configured=lambda: grant(surface))
        finally:
            surface.close()


if __name__ == '__main__':
    main()

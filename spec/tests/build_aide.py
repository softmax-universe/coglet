#!/usr/bin/env python3
"""Generate the AIDE 2 product catalog and its pin from spec/products/aide/aide.cddl."""
import argparse
import hashlib
from unittest.mock import patch

from build_companion import BINDINGS, ROOT, catalog, dump
from cddl import parse

DIR = ROOT / 'spec/products/aide'
BINDING = {
    'entries': {'aide.app': []},
    'operations': {
        'aide.request': ('aide.app', 'event', 'aide-request', None, []),
        'aide.sense': ('aide.app', 'event', 'aide-sense', None, []),
        'aide.closed': ('aide.app', 'event', 'aide-closed', None, []),
        'aide.reply': ('aide.app', 'action', 'aide-reply', 'aide-empty', []),
        **{f'aide.{name}': ('aide.app', 'action', 'aide-message', 'aide-empty', [])
           for name in ('chat_message', 'chat_state')},
        **{f'aide.{name}': ('aide.app', 'action', 'aide-message', 'aide-answer', [])
           for name in ('act', 'pull', 'subscribe', 'unsubscribe')},
    },
}


def outputs():
    with patch.dict(BINDINGS, {'aide': BINDING}):
        raw = dump(catalog('aide', parse((DIR / 'aide.cddl').read_text()))).encode()
    return {DIR / 'aide.catalog.v1.json': raw,
            DIR / 'aide.catalog.v1.sha256': (hashlib.sha256(raw).hexdigest() + '\n').encode()}


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--check', action='store_true')
    check = parser.parse_args().check
    for path, raw in outputs().items():
        if not check:
            path.write_bytes(raw)
        elif not path.exists() or path.read_bytes() != raw:
            raise SystemExit(f'stale generated file: {path.relative_to(ROOT)}')

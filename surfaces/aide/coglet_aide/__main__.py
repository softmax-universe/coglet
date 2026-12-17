"""Run the adapter beside `cogletd`, for as long as both the runtime and the relay may come and go."""
import argparse
import json
import logging
import os
from pathlib import Path
import signal
import socket
import sys
import time

from coglet_surface import ProtocolError, serve
from coglet_surface.transport import authenticate

from .relay import log
from .surface import AideSurface


def main(argv=None):
    parser = argparse.ArgumentParser(prog='coglet-aide', description=__doc__)
    parser.add_argument('--socket', type=Path, required=True, help="cogletd's private adapter socket")
    parser.add_argument('--binding', type=Path, required=True,
                        help='the binding file given to cogletd: {surface, permitted_coglets: [one]}')
    parser.add_argument('--ledger', type=Path, required=True, help='durable action receipts; created if absent')
    parser.add_argument('--bootstrap', type=Path, required=True, help="the workspace's bootstrap JSON file")
    args = parser.parse_args(argv)
    logging.basicConfig(level=logging.INFO, format='%(levelname)s %(message)s')
    binding = json.loads(args.binding.read_text())
    coglet, = binding['permitted_coglets']
    surface = AideSurface(binding['surface'], coglet, args.ledger, args.bootstrap)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    try:
        while True:
            try:
                with socket.socket(socket.AF_UNIX) as link:
                    link.connect(str(args.socket))
                    authenticate(link, runtime_uid=os.getuid())
                    serve(surface, link.fileno(), link.fileno(), configured=surface.configured, poll=surface.poll)
                log.warning('the runtime closed the link')
            except (ConnectionError, FileNotFoundError, ProtocolError) as exc:
                log.warning('no runtime: %s: %s', type(exc).__name__, exc)
            finally:
                surface.leave()
            time.sleep(1)
    finally:
        surface.close()


if __name__ == '__main__':
    main()

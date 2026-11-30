#!/usr/bin/env python3
"""Read-only loopback Console. Only explicit assets and one topology descriptor."""
import argparse
import json
import re
import ipaddress
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from schema import MAX_BYTES, parse

BASE = Path(__file__).resolve().parent
ASSETS = {'/': ('index.html', 'text/html'), '/app.js': ('app.js', 'text/javascript'),
          '/model.js': ('model.js', 'text/javascript'), '/style.css': ('style.css', 'text/css')}


def loopback_authority(value):
    """Exact literal IP authority with explicit canonical port; never DNS/wildcards."""
    match = re.fullmatch(r'(127(?:\.[0-9]{1,3}){3}|\[::1\]):([1-9][0-9]{0,4})', value)
    if not match or int(match[2]) > 65535:
        raise argparse.ArgumentTypeError('expected literal loopback authority, e.g. 127.0.0.1:62259 or [::1]:62259')
    try:
        address = ipaddress.ip_address(match[1].strip('[]'))
    except ValueError as exc:
        raise argparse.ArgumentTypeError('invalid loopback IP literal') from exc
    if not address.is_loopback:
        raise argparse.ArgumentTypeError('authority must be loopback')
    return value


def make_server(topology, port=8765, allow_hosts=()):
    # Resolve exactly once; requests cannot select a filename or a directory.
    source = Path(topology).expanduser().resolve()
    aliases = frozenset(loopback_authority(host) for host in allow_hosts)

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            hosts = self.headers.get_all('Host', [])
            if len(hosts) != 1 or hosts[0] not in aliases | {f'127.0.0.1:{server.server_port}', f'localhost:{server.server_port}'}:
                return self.respond(403, b'Loopback Host required', 'text/plain')
            if self.path == '/topology':
                try:
                    with source.open('rb') as stream:
                        raw = stream.read(MAX_BYTES + 1)
                    parse(raw)
                    # Preserve accepted bytes: reserialization can exceed the import cap
                    # through whitespace or Unicode escaping, breaking Reload of exports.
                    return self.respond(200, raw, 'application/json')
                except (OSError, ValueError, RecursionError) as exc:
                    # Do not leak absolute host paths in errors.
                    message = str(exc) if isinstance(exc, ValueError) else 'source unavailable or unreadable'
                    return self.respond(422, json.dumps({'error': message}).encode(), 'application/json')
            if self.path not in ASSETS:
                return self.respond(404, b'Not found', 'text/plain')
            name, mime = ASSETS[self.path]
            return self.respond(200, (BASE / name).read_bytes(), mime)

        def respond(self, code, content, mime):
            self.send_response(code)
            self.send_header('Content-Type', mime + '; charset=utf-8')
            self.send_header('Content-Length', str(len(content)))
            self.send_header('Cache-Control', 'no-store')
            self.send_header('X-Content-Type-Options', 'nosniff')
            self.send_header('Content-Security-Policy', "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'")
            self.end_headers()
            self.wfile.write(content)

        def log_message(self, format, *args):
            pass
    server = ThreadingHTTPServer(('127.0.0.1', port), Handler)
    return server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--topology', type=Path, default=BASE / 'fixtures/demo.json', help='exact JSON file to read on each Reload')
    parser.add_argument('--port', type=int, default=8765)
    parser.add_argument('--allow-host', type=loopback_authority, action='append', default=[], help='additional exact literal loopback Host authority for a local preview forwarder; repeatable')
    args = parser.parse_args()
    with make_server(args.topology, args.port, args.allow_host) as server:
        print(f'Console: http://127.0.0.1:{server.server_port} (offline synthetic data; Ctrl-C to stop)', flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == '__main__':
    main()

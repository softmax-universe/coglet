#!/usr/bin/env python3
"""Read-only loopback Console. Only explicit assets and one topology descriptor."""
import argparse
import json
import re
import ipaddress
import secrets
import threading
import subprocess
from live import LiveExport
from tail import Tail
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from schema import MAX_BYTES, parse, strict

BASE = Path(__file__).resolve().parent
ASSETS = {'/': ('index.html', 'text/html'), '/app.js': ('app.js', 'text/javascript'),
          '/model.js': ('model.js', 'text/javascript'), '/live_logic.js': ('live_logic.js', 'text/javascript'),
          '/style.css': ('style.css', 'text/css')}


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


def make_server(topology, port=8765, allow_hosts=(), live_export=None, coglet_cli=None, operator_socket=None):
    # Resolve exactly once; requests cannot select a filename or a directory.
    source = Path(topology).expanduser().resolve()
    aliases = frozenset(loopback_authority(host) for host in allow_hosts)
    live = LiveExport(live_export) if live_export is not None else None
    token = secrets.token_urlsafe(32)
    lock = threading.Lock()
    if (coglet_cli is None) != (operator_socket is None) or (coglet_cli and live is None):
        raise ValueError('Tail inspection requires live export, CLI and operator socket')
    tail = Tail(coglet_cli, operator_socket) if coglet_cli else None
    tail_slot = threading.BoundedSemaphore(1)

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            hosts = self.headers.get_all('Host', [])
            if len(hosts) != 1 or hosts[0] not in aliases | {f'127.0.0.1:{server.server_port}', f'localhost:{server.server_port}'}:
                return self.respond(403, b'Loopback Host required', 'text/plain')
            if self.path == '/live':
                if live is None:
                    return self.respond(404, b'Live mode disabled', 'text/plain')
                auth = self.headers.get_all('Authorization', [])
                if len(auth) != 1 or not secrets.compare_digest(auth[0], 'Bearer '+token):
                    return self.respond(403, b'Live capability required', 'text/plain')
                try:
                    with lock:
                        snapshot = live.snapshot()
                    snapshot['tail_enabled'] = tail is not None
                    return self.respond(200, json.dumps(snapshot).encode(), 'application/json')
                except (OSError, ValueError, TypeError, KeyError, RecursionError):
                    return self.respond(503, b'{"error":"Live export unavailable, invalid or stale"}', 'application/json')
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

        def do_POST(self):
            if tail is None:
                return self.send_error(501, 'Unsupported method')
            hosts = self.headers.get_all('Host', [])
            auth = self.headers.get_all('Authorization', [])
            if (len(hosts)!=1 or hosts[0] not in aliases | {f'127.0.0.1:{server.server_port}',f'localhost:{server.server_port}'}
                    or self.headers.get_all('Origin', []) != ['http://'+hosts[0]]
                    or len(auth)!=1 or not secrets.compare_digest(auth[0],'Bearer '+token)):
                return self.respond(403,b'Origin and live capability required','text/plain')
            if self.path != '/tail' or tail is None or live is None:
                return self.respond(404,b'Not found','text/plain')
            lengths = self.headers.get_all('Content-Length', [])
            if self.headers.get('Transfer-Encoding') or len(lengths)!=1 or not re.fullmatch(r'[1-9][0-9]{0,2}',lengths[0]) or int(lengths[0])>512:
                return self.respond(400,b'Bounded request required','text/plain')
            if not tail_slot.acquire(blocking=False):
                return self.respond(429,b'Log inspection already active','text/plain')
            # Release the slot before writing the response: otherwise a client that
            # has read this response can send its next request before the handler
            # thread reaches its release, and spuriously gets 429.
            try:
                self.connection.settimeout(5)
                request = strict(self.rfile.read(int(lengths[0])))
                if not isinstance(request,dict) or set(request)!={'target','from_offset'}:
                    raise ValueError('Invalid tail request')
                with lock:
                    snapshot=live.snapshot()
                target=request['target']
                node=next((n for n in snapshot['topology']['nodes'] if n['id']==target and n['kind']=='coglet'),None)
                if node is None:
                    raise ValueError('Target outside selected live scope')
                runtime=next(n for n in snapshot['topology']['nodes'] if n['kind']=='runtime' and target in n['children'])
                device=next(n['id'] for n in snapshot['topology']['nodes'] if n['kind']=='device' and runtime['id'] in n['children'])
                result=tail.read(target,device,request['from_offset'])
                with lock:
                    current=live.snapshot()
                if current['session']!=snapshot['session'] or not any(n['id']==target for n in current['topology']['nodes']):
                    raise ValueError('Live source changed during log inspection')
                result.update(target=target,session=snapshot['session'])
                code,payload,mime=200,json.dumps(result).encode(),'application/json'
            except (OSError,ValueError,TypeError,KeyError,StopIteration,RecursionError,subprocess.TimeoutExpired):
                code,payload,mime=503,b'{"error":"Log tail unavailable or not disclosed"}','application/json'
            finally:
                tail_slot.release()
            return self.respond(code,payload,mime)

        def respond(self, code, content, mime):
            self.send_response(code)
            self.send_header('Content-Type', mime + '; charset=utf-8')
            self.send_header('Content-Length', str(len(content)))
            self.send_header('Cache-Control', 'no-store')
            self.send_header('X-Content-Type-Options', 'nosniff')
            self.send_header('Referrer-Policy', 'no-referrer')
            self.send_header('Content-Security-Policy', "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'")
            self.end_headers()
            self.wfile.write(content)

        def log_message(self, format, *args):
            pass
    server = ThreadingHTTPServer(('127.0.0.1', port), Handler)
    server.live_url = f'http://127.0.0.1:{server.server_port}/#live={token}' if live else None
    return server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--topology', type=Path, default=BASE / 'fixtures/demo.json', help='exact JSON file to read on each Reload')
    parser.add_argument('--port', type=int, default=8765)
    parser.add_argument('--live-export', type=Path, help='explicit private console.json published by the router; no database/WAL access')
    parser.add_argument('--coglet-cli', type=Path, help='absolute prebuilt coglet executable for explicit log inspections')
    parser.add_argument('--operator-socket', type=Path, help='startup-selected router operator socket; requires --coglet-cli')
    parser.add_argument('--allow-host', type=loopback_authority, action='append', default=[], help='additional exact literal loopback Host authority for a local preview forwarder; repeatable')
    args = parser.parse_args()
    with make_server(args.topology, args.port, args.allow_host, args.live_export, args.coglet_cli, args.operator_socket) as server:
        print('Console: '+(server.live_url or f'http://127.0.0.1:{server.server_port} (offline synthetic data)')+' (Ctrl-C to stop)', flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == '__main__':
    main()

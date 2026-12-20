"""AIDE 2 messages as coglet events and actions. A translation with no opinion of what they say.

What an app registers, which thread it is in, what to subscribe to and which request is a repeat
are the coglet's to decide and remember. The adapter holds only the calls that await an answer.
"""
from functools import partial
import json
from pathlib import Path
import time
from uuid import UUID

from coglet_surface import Operation, Rejection, Surface, TrustedExtensionCatalog

from .relay import dumps

CATALOG = Path(__file__).resolve().parents[3] / 'spec/products/aide'
MAX_JSON = 1_000_000
MAX_EVENT_JSON = 261_000    # The runtime takes no event payload over 262,144 bytes, and drops the link.
BACKLOG = 8                 # Events in flight to the runtime. The rest wait here, so that
WAITING = 64                # (this many per app) reading the relay never stops for a slow coglet.
GRANTED_US = 10 * 365 * 86_400 * 1_000_000   # In effect, until the adapter stops.


def error(code, message):
    return dict(code=-32000, message=message, data=dict(code=code))


def text(value, limit=MAX_JSON):
    """JSON text that fits its field, or None."""
    try:
        result = dumps(value)
    except (ValueError, RecursionError):
        return None
    return result if len(result.encode()) <= limit else None


def name(value, limit):
    return type(value) is str and value != '' and text(value, limit + 2) is not None


class AideSurface(Surface):
    def __init__(self, identity, coglet, ledger, new_relay, *, allow=None):
        self.coglet, self.new_relay, self.relay = coglet, new_relay, None
        self.calls = {}     # JSON-RPC id -> (app, action id) of a call the app has not answered.
        self.apps = set()   # Apps heard from on this relay connection.
        self.waiting = {}   # app -> {key: (operation, payload)} of events the coglet has yet to be sent.
        catalog = TrustedExtensionCatalog((CATALOG / 'aide.catalog.v1.json').read_bytes(),
                                          (CATALOG / 'aide.catalog.v1.sha256').read_text().strip())
        super().__init__(identity, [coglet], ledger, create=not Path(ledger).exists(), stop=lambda: None,
                         trusted_catalog=catalog, max_receipts=100_000)
        # The ledger refuses a clock that runs backwards, as a monotonic one does after a reboot.
        origin = max(time.time_ns() // 1000, self.last_clock + 1) - time.monotonic_ns() // 1000
        self.clock = lambda: origin + time.monotonic_ns() // 1000
        operations = catalog.artifact['operations']
        if unknown := set(allow or ()) - set(operations):
            self.close()
            raise ValueError(f'unknown operations: {sorted(unknown)}')
        for op in set(allow or operations):
            binding = operations[op]
            self.register(Operation(op, binding['entry'], binding['direction'], binding['input'],
                                    binding.get('output'), (), self._prepare,
                                    partial(self._send, op.removeprefix('aide.'))))

    def configured(self):
        """The runtime is there: give the coglet its grants, and only then appear in the workspace."""
        self.grant([dict(coglet=self.coglet, operations=sorted(self.operations), resources=[],
                         expires=self.now() + GRANTED_US)])
        self.relay = self.new_relay()

    def leave(self):
        """Drop out of the workspace. Apps see the cogent as absent until the runtime is back."""
        if self.relay is not None:
            self.relay.stop()
        self.relay = None
        self.calls.clear()
        self.apps.clear()
        self.waiting.clear()

    def poll(self):
        for _ in range(64):
            item = self.relay and self.relay.take()
            if not item:
                break
            app, message = item
            if app is None:
                for app in list(self.apps):
                    self._closed(app)
            elif name(app, 64):
                self._receive_from(app, message)
        while self.waiting and self.backlog + len(self.queue) < BACKLOG:
            # Apps take turns, so that a busy one does not hold up the rest. Each one's events stay in order.
            app = next(iter(self.waiting))
            events = self.waiting.pop(app)
            if not events:
                continue
            op, payload = events.pop(next(iter(events)))
            if events:
                self.waiting[app] = events
            self.event(self.coglet, op, payload, epoch=self._get('epoch'))

    def _tell(self, op, key=None, **payload):
        """Queue an event, in place of any with the same key. False if there is no room."""
        key = key or object()
        events = self.waiting.get(payload['app'], {})
        if op not in self.operations or len(events) >= WAITING and key not in events and op != 'aide.closed':
            return False
        events[key] = op, payload   # One that replaces another keeps its place, or might never get a turn.
        self.waiting[payload['app']] = events
        return True

    def _closed(self, app):
        for key in [key for key, call in self.calls.items() if call[0] == app]:
            self._fail(self.calls.pop(key)[1], 'the app left before it answered')
        if app in self.apps:
            self.apps.remove(app)
            # Its requests still count: someone may have sent a message and left. Its readings do not.
            self.waiting[app] = {key: event for key, event in self.waiting.pop(app, {}).items()
                                 if event[0] != 'aide.sense'}
            self._tell('aide.closed', app=app)

    def _fail(self, action, why):
        self.complete(self.coglet, action, status='failed', error=Rejection('unavailable', why).error)

    def _receive_from(self, app, message):
        method, key, params = message.get('method'), message.get('id'), text(message.get('params', {}), MAX_EVENT_JSON)
        if method is None:
            self._answer(app, key, message)
        elif method == 'frontend.closed':
            self._closed(app)
        elif method == 'sense':
            # Only the newest `value` of a sensor matters, but each of its `events` does. A reading that is
            # too large, or finds no room, is missed: the sensor's `seq` shows it.
            reading = message.get('params')
            if params is not None and type(reading) is dict:
                self.apps.add(app)
                key = text(reading.get('sensor')) if 'value' in reading else None
                self._tell('aide.sense', key, app=app, params_json=params)
        elif name(method, 64) and name(key, 256):   # A request, whether or not we know the method.
            if params is None:
                self.relay.send(app, dict(id=key, error=error('too_large', 'Too large for the cogent')))
                return
            self.apps.add(app)
            if not self._tell('aide.request', app=app, id=key, method=method, params_json=params):
                self.relay.send(app, dict(id=key, error=error('busy', 'The cogent cannot take more requests')))

    def _answer(self, app, key, message):
        call = self.calls.get(key) if type(key) is str else None
        if call is None or call[0] != app or ('result' in message) == ('error' in message):
            return
        del self.calls[key]
        ok = 'result' in message
        body = text(message['result' if ok else 'error'])
        # Does nothing if the call has expired, which the coglet has then been told.
        self.complete(self.coglet, call[1],
                      result=dict(ok=ok and body is not None,
                                  body_json=body or dumps(error('too_large', 'The answer is too large'))))

    def _prepare(self, args, context):
        try:
            dumps(json.loads(args.get('params_json') or args['body_json']))
        except (ValueError, RecursionError):
            raise Rejection('invalid_argument', 'not JSON') from None
        if args['app'] not in self.apps:
            raise Rejection('not_found', 'no such app is connected')

    def _send(self, method, args, context):
        app, action = args['app'], context.action_id
        if method == 'reply':
            message = {'id': args['id'], 'result' if args['ok'] else 'error': json.loads(args['body_json'])}
        else:
            message = dict(id=str(UUID(action)), method=method.replace('_', '.'), params=json.loads(args['params_json']))
        if not self.relay or not self.relay.send(app, message):
            return self._fail(action, 'not sent: too large, or the relay is away')
        if method in ('reply', 'chat_message', 'chat_state'):
            return {}
        self.calls[message['id']] = app, action
        return None     # Completed by the app's answer, its leaving, or the deadline.

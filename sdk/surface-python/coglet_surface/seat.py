"""Python binding and host loop for ``coglet-seat``.

``Seat`` and ``step_all`` call the C interface in
``crates/coglet-seat/include/coglet_seat.h``; records are plain dicts.
``SeatHost`` answers what a seated Coglet stages: ``llm.chat`` requests with an
``llm.reply`` event and actions with an ``action.outcome`` event. An action that
waits for something to happen is held with ``Until``, so that the guest does not
spend a model call on each look.

Build the library with ``cargo build --release -p coglet-seat --lib`` and pass
its path. The first seat installs signal handlers: a program that needs its own
for SIGSEGV, SIGBUS, SIGILL or SIGFPE must install them before that.
"""
from collections import deque
from collections.abc import Callable, Mapping, Sequence
import copy
import ctypes
from dataclasses import dataclass
import json
import os
import time
import uuid
import weakref

from .codec import decode_profile, encode_profile, validate
from .surface import Rejection

__all__ = ['PENDING', 'Seat', 'SeatError', 'SeatHost', 'Step', 'Stopped', 'Until',
           'step_all']

_ACTION, _LLM_REQUEST, _LOGS, _ERROR = range(4)


class SeatError(RuntimeError):
    """A package was refused, or a host loop did not come to rest."""


class Stopped(SeatError):
    """A step was stopped. It had no effects, and the seat stays usable."""
    def __init__(self, reason: str, logs: bytes):
        super().__init__(reason)
        self.reason = reason
        self.logs = logs


@dataclass(frozen=True)
class Step:
    """What one committed step staged, each list in the guest's order."""
    actions: list[dict]
    llm_requests: list[dict]
    logs: bytes


class _Turn(ctypes.Structure):
    _fields_ = [('seat', ctypes.c_void_p), ('events', ctypes.c_char_p),
                ('events_len', ctypes.c_size_t), ('stopped', ctypes.c_int32)]


def _load(path):
    library = ctypes.CDLL(os.path.abspath(path))
    pointer, data, size = ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t
    for name, result, arguments in (
        ('open', pointer, [data, size, data, size, data, size, ctypes.c_uint64, data, size]),
        ('subscribes', ctypes.c_int32, [pointer, data, size]),
        ('step_all', None, [ctypes.POINTER(_Turn), size, ctypes.c_uint64]),
        ('output', pointer, [pointer, ctypes.c_int32, size, ctypes.POINTER(size)]),
        ('compute', ctypes.c_uint64, [pointer]),
        ('time_us', ctypes.c_uint64, [pointer]),
        ('close', None, [pointer]),
    ):
        function = getattr(library, 'coglet_seat_' + name)
        function.restype, function.argtypes = result, arguments
    return library


def _uint64(name, value):
    # ctypes would silently wrap a value that does not fit.
    if type(value) is not int or not 0 <= value < 2**64:
        raise ValueError(f'{name} must be an unsigned 64-bit integer')
    return value


class Seat:
    """One Coglet: a package, a seed and a private ``/data``.

    ``wasm`` and ``manifest`` are the bytes of the package's ``step.wasm`` and
    ``manifest.json``. ``config`` holds the game's limits, every field of
    ``Config`` in ``crates/coglet-seat/src/lib.rs``. One thread at a time may
    use a seat.
    """
    def __init__(self, library: str | os.PathLike, wasm: bytes, manifest: bytes,
                 config: Mapping, seed: int = 0):
        self._library = _load(library)
        encoded = json.dumps(dict(config)).encode()
        error = ctypes.create_string_buffer(2048)
        self._handle = self._library.coglet_seat_open(
            wasm, len(wasm), manifest, len(manifest), encoded, len(encoded),
            _uint64('seed', seed), error, len(error))
        if not self._handle:
            raise SeatError(error.value.decode(errors='replace'))
        self._finalizer = weakref.finalize(self, self._library.coglet_seat_close, self._handle)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self) -> None:
        self._finalizer()

    def _open(self):
        if not self._finalizer.alive:
            raise ValueError('the seat is closed')
        return self._handle

    def subscribes(self, kind: str) -> bool:
        raw = kind.encode()
        return bool(self._library.coglet_seat_subscribes(self._open(), raw, len(raw)))

    @property
    def compute(self) -> int:
        """Fuel used by the latest step."""
        return self._library.coglet_seat_compute(self._open())

    @property
    def time_us(self) -> int:
        """Processor time of the latest step in microseconds."""
        return self._library.coglet_seat_time_us(self._open())

    def step(self, events: Sequence[Mapping], logical_time: int) -> Step:
        """Run one step over ``common::event`` records, or raise ``Stopped``."""
        result = step_all([(self, events)], logical_time)[0]
        if isinstance(result, Stopped):
            raise result
        return result

    def _outputs(self, kind):
        length = ctypes.c_size_t()
        index = 0
        while True:
            data = self._library.coglet_seat_output(
                self._handle, kind, index, ctypes.byref(length))
            if not data:
                return
            yield ctypes.string_at(data, length.value)
            index += 1

    def _result(self, stopped):
        logs = b''.join(self._outputs(_LOGS))
        if stopped:
            return Stopped(b''.join(self._outputs(_ERROR)).decode(errors='replace'), logs)
        return Step([decode_profile(raw) for raw in self._outputs(_ACTION)],
                    [decode_profile(raw) for raw in self._outputs(_LLM_REQUEST)], logs)


def step_all(turns: Sequence[tuple[Seat, Sequence[Mapping]]],
             logical_time: int) -> list[Step | Stopped]:
    """Step many seats on the library's threads.

    Results are in the order of ``turns``. A stopped step is returned as a
    ``Stopped``, not raised. The seats must be distinct and from one library.
    The calling thread needs ``stack_bytes`` of the config and 256 KiB more.
    """
    turns = list(turns)
    _uint64('logical_time', logical_time)
    if not turns:
        return []
    if len({id(seat) for seat, _ in turns}) != len(turns):
        raise ValueError('each seat may step only once in a call')
    if len({seat._library._name for seat, _ in turns}) != 1:
        raise ValueError('seats come from different libraries')
    array = (_Turn * len(turns))()
    for slot, (seat, events) in zip(array, turns):
        if not events:
            raise ValueError('a step needs at least one event')
        raw = encode_profile(list(events))
        slot.seat, slot.events, slot.events_len = seat._open(), raw, len(raw)
    turns[0][0]._library.coglet_seat_step_all(array, len(turns), logical_time)
    return [seat._result(slot.stopped) for slot, (seat, _) in zip(array, turns)]


PENDING = object()
"""Returned by ``act`` for an action whose outcome comes later."""


@dataclass(frozen=True)
class Until:
    """Returned by ``act`` to hold a wait until there is something new.

    ``seen`` is what the guest was last shown of the thing it waits on. It is
    copied and compared with ``!=``, so leave out whatever changes all the
    time, such as a clock. ``SeatHost.observe`` ends the wait when it is given
    another value or ``news``, or when the time is up: after ``limit_us``
    microseconds, and at the action's ``deadline`` at the latest, which is the
    guest's own limit.

    With ``longest_us``, the wait that follows one that ran out is held twice
    as long as that one, up to ``longest_us``, so that a long quiet spell costs
    few model calls. ``send``, ``finish``, another action of the guest and a
    wait that ends for another reason start again at ``limit_us``.

    A held wait is not in ``pending``. ``SeatHost.wake_at`` is set while there is
    one, and ``finish`` can end it early with the action's id, for example to
    cancel it.
    """
    seen: object
    limit_us: int | None = None
    longest_us: int | None = None

    def __post_init__(self):
        for name in ('limit_us', 'longest_us'):
            if getattr(self, name) is not None:
                _uint64(name, getattr(self, name))
        if self.longest_us is not None and self.limit_us is None:
            raise ValueError('longest_us needs limit_us')


@dataclass(frozen=True)
class _Held:
    action: dict
    seen: object
    hold_us: int | None
    end: int


def _reply(request, *, output=None, error=None):
    # ``abi::llm-reply``, which the generated Python schema does not include.
    payload = {'request_id': request['id']}
    if error is None:
        validate('common::profile-map', output)
        payload |= {'status': 'succeeded', 'output': output}
    else:
        payload |= {'status': 'failed', 'error': error}
    return 'llm.reply', payload, request['correlation_id']


def _outcome(action, *, result=None, error=None):
    payload = {'id': action['id'], 'correlation_id': action['correlation_id']}
    if error is None:
        payload |= {'status': 'succeeded', 'result': {} if result is None else result}
    else:
        status = {'cancelled': 'cancelled', 'deadline_exceeded': 'expired'}
        payload |= {'status': status.get(error['code'], 'failed'), 'error': error}
    validate('common::action-outcome', payload)
    return 'action.outcome', payload, action['correlation_id']


class SeatHost:
    """Steps a seat until nothing is left to answer.

    ``model(request)`` gets an ``abi::llm-request`` with capability ``llm.chat``
    and returns the reply's output. ``act(action)`` gets a ``common::action``
    and returns its result, ``PENDING`` to report it later with ``finish``, or
    ``Until`` to hold it as a wait that ``observe`` ends.
    Outputs and results are CBOR profile maps: dicts without floats. A result of
    ``None`` means an empty one.
    Either raises ``Rejection`` to tell the guest it failed. Actions are not
    checked beyond what the seat checks: ``act`` validates the arguments and
    enforces the deadline. Neither callback may call back into the host.

    Any other exception of a callback, or a result that is not a CBOR profile
    map, also tells the guest that the call failed, without the exception's
    text, and is then raised. The answer stays queued, with everything else the
    guest staged, until ``resume``, ``send``, ``finish`` or ``observe``.

    ``Stopped`` passes through. The stopped step's event is dropped, so a guest
    that waited for it is not told again.

    One call steps at most ``max_steps`` times and then raises ``SeatError``,
    so a guest cannot keep calling the model forever. ``clock`` returns the
    logical time in microseconds. ``log`` receives each step's log bytes.
    """
    def __init__(self, seat, *, model: Callable[[dict], dict],
                 act: Callable[[dict], object],
                 source: str = 'surface:' + '0' * 64,
                 clock: Callable[[], int] = lambda: time.monotonic_ns() // 1000,
                 max_steps: int = 64, log: Callable[[bytes], None] | None = None):
        self.seat = seat
        self._model, self._act, self._log = model, act, log
        self._source, self._clock, self._max_steps = source, clock, max_steps
        self._seq = 0
        self._work = deque()
        self._pending = {}
        self._held = {}
        self._ran_out_us = 0

    @property
    def pending(self) -> list[dict]:
        """Actions waiting for ``finish``, oldest first. Held waits are not here."""
        return list(self._pending.values())

    @property
    def wake_at(self) -> int | None:
        """The ``clock`` time at which the next held wait runs out, or ``None``."""
        return min((held.end for held in self._held.values()), default=None)

    def send(self, kind: str, payload: Mapping,
             correlation_id: str | None = None) -> list[dict]:
        """Deliver an event of the game, then ``resume``."""
        event = (kind, dict(payload), correlation_id or uuid.uuid4().hex)
        validate('common::event', self._event(*event, seq=0, logical_time=0))
        self._work.append(('event', event))
        self._ran_out_us = 0
        return self.resume()

    def finish(self, action_id: str, result: Mapping | None = None, *,
               error: Rejection | None = None) -> list[dict]:
        """Report the outcome of a pending action or a held wait, then ``resume``."""
        held = self._held.get(action_id)
        action = held.action if held else self._pending[action_id]
        event = (_outcome(action, result=result) if error is None
                 else _outcome(action, error=error.error))
        self._pending.pop(action_id, None)
        self._held.pop(action_id, None)
        self._work.append(('event', event))
        self._ran_out_us = 0
        return self.resume()

    def observe(self, seen: object, result: Mapping | None = None, *,
                news: bool = False) -> list[dict]:
        """End the held waits that are over, then ``resume``.

        Call it on every look at what the guest waits on, and at ``wake_at``.
        ``seen`` is compared with each wait's ``Until.seen``, and ``news`` says
        that there is input the guest has not been shown, which ends every wait.
        Give such input here rather than to ``send``: the guest is still in the
        turn that waits. With no
        wait held, this delivers nothing, so ``send`` what is new then.

        An ended wait succeeds with ``result``, such as the new state and the
        input, and ``ended`` added: ``input``, ``changed`` or ``timeout``. A look
        that ends nothing calls neither the guest nor the model.
        """
        now = self._clock()
        ended = []
        for action_id, held in self._held.items():
            why = ('input' if news else 'changed' if seen != held.seen
                   else 'timeout' if now >= held.end else None)
            if why:
                event = _outcome(held.action,
                                 result={**(result or {}), 'ended': why})
                ended.append((action_id, why, event))
        if ended:
            ran_out = all(why == 'timeout' for _, why, _ in ended)
            self._ran_out_us = max(
                self._held[i].hold_us or 0 for i, _, _ in ended) if ran_out else 0
        for action_id, _, event in ended:
            del self._held[action_id]
            self._work.append(('event', event))
        return self.resume()

    def resume(self) -> list[dict]:
        """Answer and step until no work is queued. Returns ``pending``."""
        steps = 0
        while self._work:
            what, item = self._work[0]
            if what == 'event':
                if steps == self._max_steps:
                    raise SeatError(f'the guest was still busy after {steps} steps')
                steps += 1
            self._work.popleft()
            if what == 'event':
                self._step(item)
            elif what == 'request':
                self._ask(item)
            else:
                self._do(item)
        return self.pending

    def _event(self, kind, payload, correlation_id, *, seq, logical_time):
        return {'source': self._source, 'kind': kind, 'seq': seq,
                'logical_time': logical_time, 'payload': payload,
                'correlation_id': correlation_id}

    def _step(self, item):
        self._seq += 1
        now = self._clock()
        try:
            step = self.seat.step(
                [self._event(*item, seq=self._seq, logical_time=now)], now)
        except Stopped as stopped:
            if self._log:
                self._log(stopped.logs)
            raise
        self._work.extend(('action', action) for action in step.actions)
        self._work.extend(('request', request) for request in step.llm_requests)
        if self._log:
            self._log(step.logs)

    def _ask(self, request):
        try:
            if request['capability'] != 'llm.chat':
                raise Rejection('permission_denied', 'this host answers only llm.chat')
            event = _reply(request, output=self._model(request))
        except Rejection as refused:
            event = _reply(request, error=refused.error)
        except Exception:
            error = Rejection('unavailable', 'the model call failed').error
            self._work.append(('event', _reply(request, error=error)))
            raise
        self._work.append(('event', event))

    def _do(self, action):
        try:
            result = self._act(action)
            if not isinstance(result, Until):
                self._ran_out_us = 0  # the guest does more than wait
            if result is PENDING:
                self._pending[action['id']] = action
                return
            if isinstance(result, Until):
                self._hold(action, result)
                return
            event = _outcome(action, result=result)
        except Rejection as refused:
            self._ran_out_us = 0
            event = _outcome(action, error=refused.error)
        except Exception:
            self._ran_out_us = 0
            error = Rejection('unavailable', 'the action failed; it may have happened').error
            self._work.append(('event', _outcome(action, error=error)))
            raise
        self._work.append(('event', event))

    def _hold(self, action, until):
        hold, end = until.limit_us, action['deadline']
        if hold is not None:
            if until.longest_us is not None:
                hold = max(hold, min(2 * self._ran_out_us, until.longest_us))
            end = min(end, self._clock() + hold)
        self._held[action['id']] = _Held(action, copy.deepcopy(until.seen), hold, end)

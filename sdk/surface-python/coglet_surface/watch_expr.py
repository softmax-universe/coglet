"""Bounded, caller-owned evaluation of the shared Rust watch-expression AST.

    from coglet_surface.watch_expr import evaluate, score

    expr = {"op": "Changed", "expr": {"op": "Read", "pointer": "/hungry"}}
    assert evaluate(expr, {"hungry": True}, previous={"hungry": False}) is True
    assert score(True) == 510  # integer thousandths, not Python truthiness

``evaluate`` accepts decoded JSON builtins, not source code. Each call owns its
meter and detached intermediate/results; it retains no snapshots or rule state.
Limits cover the aggregate input (AST/current/previous), each intermediate and
returned value, nesting, nodes, and cumulative operations. Admission validates
all input, including unused branches. Floats, custom objects and cycles refuse.
An EvalError never changes the supplied AST or snapshots.

Kernels are explicitly supplied trusted Python functions with signature
``kernel(args: list, budget: Budget) -> JSON``. They must be deterministic,
read-only, and call ``budget.charge`` BEFORE doing work. Arguments are detached;
results are validated, metered and copied. This is not a sandbox or a timeout
for arbitrary Python: callers must trust kernel code, including its closures.
No kernels, grants, host access, watches, laws or model calls are installed.
"""

from dataclasses import dataclass
import json
from typing import Callable, Mapping

__all__ = ["Budget", "EvalError", "Exhausted", "Invalid", "Limits",
           "MissingKernel", "evaluate", "score"]


class EvalError(ValueError):
    """Deterministic expression refusal; no partial result is returned."""


class Exhausted(EvalError):
    """An operation, byte, or node allowance was exhausted."""


class Invalid(EvalError):
    """Malformed AST, non-JSON value, depth overflow, or invalid operand."""


class MissingKernel(EvalError):
    """A reached Call has no explicitly supplied trusted implementation."""

    def __init__(self, name: str):
        self.name = name
        super().__init__("missing kernel: " + name)


@dataclass(frozen=True)
class Limits:
    """Finite per-call allowances. Depth cannot exceed the Rust limit of 64."""

    max_input_bytes: int = 1_048_576
    max_nodes: int = 16_384
    max_depth: int = 64
    max_output_bytes: int = 1_048_576
    max_operations: int = 1_000_000

    def __post_init__(self):
        for value in vars(self).values():
            if type(value) is not int or value < 0:
                raise Invalid("limits must be nonnegative integers")
        if self.max_depth > 64:
            raise Invalid("depth limit exceeds 64")


class Budget:
    """A monotonic operation meter, also passed to trusted kernels."""

    def __init__(self, operations: int):
        if type(operations) is not int or operations < 0:
            raise Invalid("invalid operation budget")
        self._limit = operations
        self._used = 0

    @property
    def used(self) -> int:
        return self._used

    def charge(self, operations: int = 1) -> None:
        if type(operations) is not int or operations < 0:
            raise Invalid("invalid charge")
        if operations > self._limit - self._used:
            raise Exhausted("operations")
        self._used += operations


class _Values:
    """Charge before copying; size is compact UTF-8 JSON, including escaping."""

    def __init__(self, limits, budget, byte_limit):
        self.limits, self.budget = limits, budget
        self.bytes_left, self.nodes_left = byte_limit, limits.max_nodes

    def take(self, size):
        if size > self.bytes_left:
            raise Exhausted("bytes")
        self.budget.charge(size)
        self.bytes_left -= size

    def string(self, value):
        # Reject before allocating an encoded representation of a huge string.
        if len(value) > self.bytes_left:
            raise Exhausted("bytes")
        try:
            size = len(json.dumps(value, ensure_ascii=False).encode("utf-8"))
        except UnicodeError:
            raise Invalid("invalid Unicode") from None
        self.take(size)

    def walk(self, value, copy=False, depth=0):
        if depth > self.limits.max_depth:
            raise Invalid("value depth")
        if self.nodes_left == 0:
            raise Exhausted("nodes")
        self.nodes_left -= 1
        self.budget.charge()
        kind = type(value)
        if kind is str:
            self.string(value)
        elif value is None or kind is bool:
            self.take(4 if value is None or value is True else 5)
        elif kind is int:
            if not -(1 << 63) <= value < (1 << 64):
                raise Invalid("integer out of JSON/Rust range")
            self.take(len(str(value)))
        elif kind is list or kind is dict:
            if len(value) > self.nodes_left:
                raise Exhausted("nodes")
            self.take(2 + max(0, len(value) - 1))
            if kind is list:
                if copy:
                    return [self.walk(v, True, depth + 1) for v in value]
                for v in value:
                    self.walk(v, False, depth + 1)
            else:
                out = {}
                for key, child in value.items():
                    if type(key) is not str:
                        raise Invalid("object keys must be strings")
                    self.string(key)
                    self.take(1)
                    result = self.walk(child, copy, depth + 1)
                    if copy:
                        out[key] = result
                if copy:
                    return out
        else:
            raise Invalid("expected integer-only JSON builtins")
        return value if copy else None


_FIELDS = {
    "Literal": ("value",), "Read": ("pointer",), "Item": ("pointer",),
    "Not": ("expr",), "All": ("exprs",), "Any": ("exprs",),
    "Eq": ("left", "right"), "Lt": ("left", "right"),
    "Count": ("list",), "Some": ("list", "predicate"),
    "Filter": ("list", "predicate"), "MinBy": ("list", "key"),
    "Changed": ("expr",), "Call": ("name", "args"),
}


def _validate(expr, budget, depth, max_depth):
    budget.charge()
    if depth > max_depth or type(expr) is not dict:
        raise Invalid("expression depth or shape")
    op = expr.get("op")
    if type(op) is not str or op not in _FIELDS:
        raise Invalid("unknown expression op")
    fields = _FIELDS[op]
    if set(expr) != {"op", *fields}:
        raise Invalid("expression fields")
    if op == "Literal":
        return
    if op in ("Read", "Item"):
        if type(expr["pointer"]) is not str:
            raise Invalid("pointer must be a string")
        return
    if op in ("All", "Any", "Call"):
        children = expr["args" if op == "Call" else "exprs"]
        if type(children) is not list:
            raise Invalid("expression list")
        if op == "Call" and type(expr["name"]) is not str:
            raise Invalid("kernel name")
    else:
        children = (expr[field] for field in fields)
    for child in children:
        _validate(child, budget, depth + 1, max_depth)


def _boolean(value):
    if type(value) is not bool:
        raise Invalid("expected boolean")
    return value


def _integer(value):
    if type(value) is not int or not -(1 << 63) <= value < (1 << 63):
        raise Invalid("expected signed 64-bit integer")
    return value


def score(value) -> int:
    """Convert a strict boolean or integer 0..1000 to Rust think thousandths."""
    if type(value) is bool:
        return 510 if value else 0
    if type(value) is int and 0 <= value <= 1000:
        return value
    raise Invalid("expected boolean or score 0..1000")


def _equal(left, right, budget):
    budget.charge()
    if type(left) is not type(right):
        return False
    if type(left) is list:
        return len(left) == len(right) and all(
            _equal(a, b, budget) for a, b in zip(left, right))
    if type(left) is dict:
        return left.keys() == right.keys() and all(
            _equal(v, right[k], budget) for k, v in left.items())
    return left == right


def _pointer(root, pointer):
    if pointer == "":
        return root
    if not pointer.startswith("/"):
        raise Invalid("invalid JSON pointer")
    for token in pointer[1:].split("/"):
        token = token.replace("~1", "/").replace("~0", "~")
        if type(root) is dict and token in root:
            root = root[token]
        elif (type(root) is list and token.isascii() and token.isdigit()
              and (token == "0" or not token.startswith("0"))
              and len(token) <= 20):
            index = int(token)
            if index >= len(root):
                raise Invalid("missing pointer")
            root = root[index]
        else:
            raise Invalid("missing pointer")
    return root


_ABSENT = object()


def evaluate(expr, observation, *, previous=_ABSENT,
             kernels: Mapping[str, Callable] | None = None,
             limits: Limits | None = None, budget: Budget | None = None):
    """Evaluate a shared Expr dict; return detached JSON or raise EvalError.

    Omitting ``previous`` means no previous snapshot (Changed returns false
    without evaluating its child). ``previous=None`` supplies a JSON null snapshot.
    Limits are per call; kernel work shares the cumulative operation meter.
    An optional caller-owned Budget additionally bounds work across calls; charges
    are retained on refusal. No budget means the original independent-call meter.
    """
    limits = Limits() if limits is None else limits
    if type(limits) is not Limits:
        raise Invalid("expected Limits")
    if budget is None:
        budget = Budget(limits.max_operations)
    elif type(budget) is not Budget:
        raise Invalid("expected Budget")
    else:
        shared = budget

        class CallBudget(Budget):
            def charge(self, operations=1):
                super().charge(operations)
                shared.charge(operations)

        budget = CallBudget(limits.max_operations)
    inputs = _Values(limits, budget, limits.max_input_bytes)
    for value in (expr, observation) + (() if previous is _ABSENT else (previous,)):
        inputs.walk(value)
    _validate(expr, budget, 0, limits.max_depth)

    def copy(value):
        return _Values(limits, budget, limits.max_output_bytes).walk(value, True)

    def run(e, obs, prev, item, depth=0):
        if depth > limits.max_depth:
            raise Invalid("expression depth")
        budget.charge()
        op = e["op"]

        def child(key):
            return run(e[key], obs, prev, item, depth + 1)

        if op == "Literal":
            return copy(e["value"])
        if op in ("Read", "Item"):
            budget.charge(len(e["pointer"].encode("utf-8")))
            return copy(_pointer(obs if op == "Read" else item, e["pointer"]))
        if op == "Not":
            return not _boolean(child("expr"))
        if op in ("All", "Any"):
            want = op == "All"
            for entry in e["exprs"]:
                value = _boolean(run(entry, obs, prev, item, depth + 1))
                if value != want:
                    return value
            return want
        if op == "Eq":
            return _equal(child("left"), child("right"), budget)
        if op == "Lt":
            return _integer(child("left")) < _integer(child("right"))
        if op == "Changed":
            return False if prev is _ABSENT else not _equal(
                child("expr"), run(e["expr"], prev, _ABSENT, item, depth + 1), budget)
        if op == "Call":
            name = e["name"]
            budget.charge(len(name.encode("utf-8")))
            args = [run(a, obs, prev, item, depth + 1) for a in e["args"]]
            if kernels is None or name not in kernels:
                raise MissingKernel(name)
            return copy(kernels[name](args, budget))
        values = child("list")
        if type(values) is not list:
            raise Invalid("expected array")
        if op == "Count":
            return len(values)
        if op in ("Some", "Filter"):
            out = []
            output = _Values(limits, budget, limits.max_output_bytes)
            output.take(2)
            for value in values:
                yes = _boolean(run(e["predicate"], obs, prev, value, depth + 1))
                if yes:
                    if op == "Some":
                        return True
                    if out:
                        output.take(1)
                    out.append(output.walk(value, True, 1))
            return False if op == "Some" else out
        best, best_key = None, None
        for value in values:
            key = _integer(run(e["key"], obs, prev, value, depth + 1))
            if best_key is None or key < best_key:
                best, best_key = value, key
        return copy(best)

    return copy(run(expr, observation, previous, None))

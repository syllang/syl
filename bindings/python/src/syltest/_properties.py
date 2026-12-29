"""A small symbolic language for host-authored formal properties."""

from __future__ import annotations

import json
import re
from dataclasses import dataclass
from typing import Any

from ._values import Driven, encode


@dataclass(frozen=True, slots=True, eq=False)
class Expr:
    """A symbolic bit vector. Use &, |, ~ and .implies() to combine propositions."""

    _op: str
    _args: tuple[Expr | str, ...]

    def __bool__(self) -> bool:
        raise TypeError("symbolic expression in Python condition. Use &, |, ~ or .implies()")

    def __invert__(self) -> Expr:
        return Expr("not", (self,))

    def __and__(self, other: Expr) -> Expr:
        return Expr("and", (self, other))

    def __or__(self, other: Expr) -> Expr:
        return Expr("or", (self, other))

    def __eq__(self, other: object) -> Expr:  # type: ignore[override]
        return Expr("eq", (self, _operand(other)))

    def __ne__(self, other: object) -> Expr:  # type: ignore[override]
        return Expr("neq", (self, _operand(other)))

    def implies(self, consequent: Expr) -> Expr:
        return Expr("implies", (self, consequent))

    def past(self) -> Expr:
        """The value at the previous active rising edge."""
        return Expr("past", (self,))


def _operand(value: object) -> Expr:
    if isinstance(value, Expr):
        return value
    if isinstance(value, (str, bool)):
        return bits(value)
    if isinstance(value, int):
        raise TypeError(
            "formal comparisons require a bit constant such as bits(17, width=8). "
            "Use True or False for one bit"
        )
    raise TypeError("compare a symbolic expression with another expression or a bit constant")


def port(name: str) -> Expr:
    """A physical top port. The compiler checks width, direction and eligibility."""
    if not isinstance(name, str) or not name:
        raise ValueError("port needs a name")
    return Expr("port", (name,))


def bits(value: Driven, width: int | None = None) -> Expr:
    """Exact-width unsigned constant. Integers use their minimum width by default."""
    raw = encode(value)
    if not raw.isascii() or raw.strip("01"):
        raise ValueError("formal constants must contain only 0 and 1")
    if width is None:
        width = len(raw)
    if type(width) is not int or not len(raw) <= width <= 4096:
        raise ValueError("formal constant must fit in its specified width (1 to 4096)")
    return Expr("bits", (raw.zfill(width),))


@dataclass(frozen=True, slots=True, eq=False)
class Property:
    """A named assertion, assumption or reachability goal."""

    name: str
    kind: str
    expr: Expr
    enable: Expr | None = None


def check(name: str, expr: Expr, *, enable: Expr | None = None) -> Property:
    """Ask the solver to prove an assertion on each enabled post-reset sample."""
    return Property(name, "assert", expr, enable)


def assume(name: str, expr: Expr, *, enable: Expr | None = None) -> Property:
    """Constrain inputs on each enabled post-reset sample."""
    return Property(name, "assume", expr, enable)


def cover(name: str, expr: Expr, *, enable: Expr | None = None) -> Property:
    """Ask the solver for one enabled post-reset sample satisfying expr."""
    return Property(name, "cover", expr, enable)


def properties_json(properties: tuple[Property, ...], mode: str) -> str:
    """Bound expansion of shared expression trees before serializing them."""
    if not 1 <= len(properties) <= 64:
        raise ValueError("expected 1 to 64 properties")
    nodes = 0

    def visit(expr: object, depth: int = 1, in_past: bool = False) -> dict[str, Any]:
        nonlocal nodes
        nodes += 1
        if nodes > 1024 or depth > 32:
            raise ValueError("formal expression exceeds 1024 nodes or depth 32")
        if not isinstance(expr, Expr):
            raise TypeError("expected a symbolic expression built with port() or bits()")
        op, args = expr._op, expr._args
        if op in ("port", "bits") and len(args) == 1 and isinstance(args[0], str):
            return {op: args[0]}
        if op in ("not", "past") and len(args) == 1:
            if op == "past" and in_past:
                raise ValueError("nested past is unsupported")
            return {op: visit(args[0], depth + 1, in_past or op == "past")}
        if op in ("eq", "neq", "and", "or", "implies") and len(args) == 2:
            return {op: [visit(arg, depth + 1, in_past) for arg in args]}
        raise ValueError(f"invalid formal expression {op!r}")

    entries = []
    names: set[str] = set()
    for prop in properties:
        if not isinstance(prop, Property):
            raise TypeError("use check(), assume() or cover() to name a property")
        if prop.name in names or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}", prop.name):
            raise ValueError(f"duplicate or invalid property name {prop.name!r}")
        names.add(prop.name)
        if prop.kind not in ("assert", "assume", "cover"):
            raise ValueError(f"invalid property kind {prop.kind!r}")
        if prop.kind == "cover" and mode != "cover":
            raise ValueError("use design.cover(...) for a cover property")
        data: dict[str, Any] = {"name": prop.name, "kind": prop.kind, "expr": visit(prop.expr)}
        if prop.enable is not None:
            data["enable"] = visit(prop.enable)
        entries.append(data)
    text = json.dumps({"schema_version": 1, "properties": entries}, separators=(",", ":"))
    if len(text) > 64 * 1024:
        raise ValueError("formal properties exceed 64 KiB")
    return text

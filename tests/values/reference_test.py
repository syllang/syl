"""Independent integer arithmetic and single-output Syl probe construction."""

from __future__ import annotations

import hashlib
import json
from dataclasses import dataclass, field


@dataclass(frozen=True)
class Word:
    width: int
    signed: bool = False

    def __post_init__(self):
        if self.width < 1:
            raise ValueError("Word width must be positive")

    @property
    def minimum(self):
        return -(1 << (self.width - 1)) if self.signed else 0

    @property
    def maximum(self):
        return self.minimum + (1 << self.width) - 1

    def wrap(self, value):
        """Interpret the low bits after one typed operation."""
        return self.minimum + (value - self.minimum) % (1 << self.width)

    def bits(self, value):
        """Check the destination range before encoding the result."""
        if not self.minimum <= value <= self.maximum:
            raise ValueError(f"{value} outside {self}")
        return f"{value % (1 << self.width):0{self.width}b}"

    def __str__(self):
        return f"{'S' if self.signed else 'U'}Int<{self.width}>"


@dataclass(frozen=True)
class Case:
    key: str
    group: str
    source: str
    expected: str | None
    code: str | None = None

    def __post_init__(self):
        if (self.expected is None) != bool(self.code):
            raise ValueError(f"{self.key} needs exactly one bit pattern or diagnostic")
        if self.expected is not None and (not self.expected or set(self.expected) - {"0", "1"}):
            raise ValueError(f"{self.key} needs a binary bit pattern")

    @property
    def id(self):
        return hashlib.sha256(self.source.encode()).hexdigest()[:12]

    def json_line(self):
        row = dict(id=self.id, key=self.key, group=self.group, source=self.source,
                   expected=self.expected, codes=[self.code] if self.code else [])
        return json.dumps(row, separators=(",", ":")) + "\n"


def decl(name, ty, expr):
    annotation = f": {ty}" if ty else ""
    return f"const {name}{annotation} = {expr}"


def identity(ty):
    return f"fn hold(a: {ty}) -> {ty} {{ return a }}"


def equality(ty):
    return f"fn same(a: {ty}, b: {ty}) -> bool {{ return a == b }}"


def choose(flag):
    return f"if {flag} {{ q := 1 }} else {{ q := 0 }}"


@dataclass
class Probe:
    """In a cross-scope case, X is global but its consumer is local."""

    scope: str
    top: list[str] = field(default_factory=list)
    local: list[str] = field(default_factory=list)

    @property
    def origin(self):
        return self.local if self.scope == "local" else self.top

    @property
    def sink(self):
        return self.top if self.scope == "top" else self.local

    def finish(self, key, group, ty, expected, drive="q := X", code=None):
        output = "UInt<8>" if ty == "nat" else ty
        lines = [*self.top, f"cell Top() -> q: {output} {{"]
        lines.extend("    " + line for line in [*self.local, drive])
        return Case(key, group, "\n".join([*lines, "}", ""]), expected, code)

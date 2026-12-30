"""Lossless MSB-first values at the simulator boundary."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TypeAlias

from ._errors import UnknownValue


@dataclass(frozen=True, slots=True, eq=False)
class Value:
    """One sampled four-state value. Integer conversion is unsigned and exact."""

    bits: str

    def __post_init__(self) -> None:
        if not isinstance(self.bits, str) or not self.bits or self.bits.strip("01xzXZ"):
            raise ValueError("expected a nonempty MSB-first string containing only 0, 1, X, Z")
        if "X" in self.bits or "Z" in self.bits:
            object.__setattr__(self, "bits", self.bits.lower())

    @property
    def width(self) -> int:
        return len(self.bits)

    @property
    def is_known(self) -> bool:
        return "x" not in self.bits and "z" not in self.bits

    @property
    def signed(self) -> int:
        """Two's complement value at the sampled width."""
        return int(self) - ((1 << self.width) if self.bits[0] == "1" else 0)

    def __str__(self) -> str:
        return self.bits

    def __int__(self) -> int:
        if not self.is_known:
            raise UnknownValue(f"cannot convert {self.bits!r} to an integer")
        return int(self.bits, 2)

    def __index__(self) -> int:
        return int(self)

    def __bool__(self) -> bool:
        return bool(int(self))

    def __eq__(self, other: object) -> bool:
        if isinstance(other, Value):
            return self.bits == other.bits
        if isinstance(other, int):
            return int(self) == other
        if isinstance(other, str):
            return self.bits == other.lower()
        return NotImplemented


Driven: TypeAlias = int | str | Value


def encode(value: Driven) -> str:
    if isinstance(value, int):
        if value < 0:
            raise ValueError("use an unsigned integer or provide the complete two's complement bits")
        return format(value, "b")
    if isinstance(value, str):
        return Value(value).bits
    if isinstance(value, Value):
        return value.bits
    raise TypeError("expected an unsigned integer, boolean, four-state string or Value")

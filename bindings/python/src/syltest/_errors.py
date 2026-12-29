"""Failures retain the distinguishing evidence from the compiler and test engine."""

from __future__ import annotations

from typing import Any


class SylError(Exception):
    """Base class for syltest errors."""


class SylcError(SylError):
    """The compiler could not start or did not produce a usable result."""

    def __init__(self, message: str, *, diagnostics: str = "", exit_code: int | None = None):
        self.diagnostics = diagnostics
        self.exit_code = exit_code
        super().__init__(message + (f"\n{diagnostics.strip()}" if diagnostics.strip() else ""))


class ProtocolError(SylcError):
    """The compiler's response does not match the expected protocol."""


class SessionTimeout(SylcError, TimeoutError):
    """The process deadline expired and the compiler was stopped."""


class SimulationError(SylError):
    """A rejected request or a runtime error in the simulated design."""

    def __init__(self, response: dict[str, Any], *, diagnostics: str = ""):
        self.response = response
        self.diagnostics = diagnostics
        error = response["error"]
        self.code: str = error["code"]
        self.phase: str = error["phase"]
        self.step: int = response["step"]
        self.cycle: int = response["cycle"]
        self.terminal: bool = response["terminal"]
        self.path: str | None = error.get("path")
        self.attempted_cycle: int | None = error.get("attempted_cycle")
        self.location: dict[str, Any] | None = error.get("location")
        self.logs: tuple[str, ...] = tuple(response.get("logs", ()))
        self.logs_truncated: bool = response.get("logs_truncated", False)
        self.warnings: tuple[dict[str, Any], ...] = tuple(response.get("warnings", ()))
        self.warnings_truncated: bool = response.get("warnings_truncated", False)
        self.expected: str | None = error.get("expected")
        self.actual: str | None = error.get("actual")
        super().__init__(
            f"{self.code} at step {self.step}, cycle {self.cycle} ({self.phase}): {error['message']}"
        )


class Mismatch(SimulationError, AssertionError):
    """A settled sample differed from the requested value."""


class AssertionFailed(SimulationError, AssertionError):
    """An assertion in the design failed."""


class WaitTimeout(SylError, AssertionError):
    """The chosen condition was still false at the last allowed clock pulse."""


class ReplayError(SylError, AssertionError):
    """The recording was incomplete or the simulation diverged from it."""


class UnknownValue(SylError, ValueError):
    """A numeric or boolean conversion would discard X or Z bits."""

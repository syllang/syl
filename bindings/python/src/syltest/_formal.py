"""Formal jobs use the same design selection as interactive simulation."""

from __future__ import annotations

import os
import subprocess
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Any, Iterable

from ._channel import parse
from ._errors import ProtocolError, SessionTimeout, SylcError
from ._properties import Property, properties_json

if TYPE_CHECKING:
    from ._design import Design, PathLike

_SUCCESS = {"prove": "proved", "bmc": "bounded", "cover": "covered", "replay": "reproduced"}
_FAILURES = {"failed", "unknown", "timeout", "missing_tool", "error"}


@dataclass(frozen=True, slots=True)
class FormalResult:
    """A complete solver or replay report, including nonzero exit results."""

    mode: str
    status: str
    report: dict[str, Any]
    diagnostics: str
    exit_code: int
    out_dir: Path | None
    _design: Design = field(repr=False)

    def __bool__(self) -> bool:
        raise TypeError("choose an exact verdict with .expect(...) or inspect .status")

    def expect(self, status: str) -> FormalResult:
        """Assert an exact verdict, distinguishing bounded success from a proof."""
        if self.status != status:
            raise AssertionError(
                f"{self.mode}: expected {status!r}, got {self.status!r}. "
                f"{self.report.get('message', '')}\n{self.diagnostics}"
            )
        return self

    @property
    def native_status(self) -> str | None:
        """Native confirmation of a solver failure, when attempted."""
        value = self.report.get("native_replay", {}).get("status")
        return value if isinstance(value, str) else None

    @property
    def failure(self) -> dict[str, Any] | None:
        value = self.report.get("native_replay", self.report).get("failure")
        return value if isinstance(value, dict) else None

    @property
    def counterexample(self) -> Path | None:
        """A native replay file, distinct from a solver-only witness."""
        if self.status != "failed" or self.native_status != "reproduced" or self.out_dir is None:
            return None
        witness: str = self.report["native_replay"]["counterexample"]
        return self.out_dir / witness

    def replay(
        self, *, vcd: PathLike | None = None, stimulus_out: PathLike | None = None
    ) -> FormalResult:
        """Recheck this counterexample against the selected design."""
        witness = self.counterexample
        if witness is None:
            raise ValueError("no natively reproduced counterexample for this result")
        return self._design.replay(witness, vcd=vcd, stimulus_out=stimulus_out)


def _result(design: Design, mode: str, command: list[str], deadline: float) -> FormalResult:
    try:
        proc = subprocess.run(
            command, cwd=design.cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=deadline
        )
    except subprocess.TimeoutExpired as exc:
        raise SessionTimeout(f"sylc {mode} exceeded its process deadline") from exc
    except OSError as exc:
        raise SylcError(f"could not start {command[0]}: {exc}") from exc
    diagnostics = proc.stderr.decode("utf-8", errors="replace")
    if not proc.stdout.strip():
        raise SylcError(
            f"sylc {mode} produced no report", diagnostics=diagnostics, exit_code=proc.returncode
        )
    try:
        report = parse(proc.stdout)
        status = report["status"]
        if mode == "replay":
            failures = {"mismatch", "invalid", "error"}
        else:
            failures = _FAILURES | ({"unreached"} if mode == "cover" else set())
        if (
            type(report["schema_version"]) is not int
            or report["schema_version"] != 1
            or report["mode"] != mode
            or not isinstance(report["top"], str)
            or (design.top is not None and report["top"] != design.top)
            or status not in failures | {_SUCCESS[mode]}
            or proc.returncode != int(status in failures)
        ):
            raise ValueError("inconsistent mode, design, status or exit code")
        directory = None if mode == "replay" else design.cwd / report["out_dir"]
    except (KeyError, TypeError, ValueError, ProtocolError) as error:
        raise ProtocolError(
            f"invalid sylc {mode} result: {error}", diagnostics=diagnostics,
            exit_code=proc.returncode,
        ) from error
    return FormalResult(mode, status, report, diagnostics, proc.returncode, directory, design)


def run_job(
    design: Design,
    mode: str,
    properties: tuple[Property, ...],
    depth: int,
    solver: str,
    timeout: int,
    out_dir: PathLike | None,
    assume_stream: str | Iterable[str],
    reset_cycles: int | None,
    goal: str | None = None,
    stream: str | None = None,
) -> FormalResult:
    if type(timeout) is not int or not 1 <= timeout <= 2**32 - 1:
        raise ValueError("timeout must be a positive whole number of seconds")
    if type(depth) is not int or not 1 <= depth <= 2**32 - 1:
        raise ValueError("depth must be a positive integer")
    command = design._command("cover" if mode == "cover" else "prove")
    command += ["--json", "--depth", str(depth), "--solver", solver, "--timeout", str(timeout)]
    if mode == "bmc":
        command.append("--bmc")
    if reset_cycles is not None:
        command += ["--reset-cycles", str(reset_cycles)]
    if out_dir is not None:
        command += ["--out-dir", os.fspath(out_dir)]
    for name in [assume_stream] if isinstance(assume_stream, str) else assume_stream:
        command += ["--assume-stream", name]
    text = properties_json(properties, mode) if properties else None
    if mode == "cover":
        targets = sum(p.kind == "cover" for p in properties)
        if targets + (goal is not None) + (stream is not None) != 1:
            raise ValueError("choose one cover property, goal or stream")
        if goal is not None:
            command += ["--goal", goal]
        if stream is not None:
            command += ["--cover-stream", stream]
    # sylc enforces the solver timeout itself and reports a distinct timeout verdict.
    deadline = timeout + 30
    if text is None:
        return _result(design, mode, command, deadline)
    with tempfile.TemporaryDirectory(prefix="syltest-") as folder:
        path = Path(folder) / "properties.json"
        path.write_text(text, encoding="utf-8")
        return _result(design, mode, command + ["--properties", str(path)], deadline)


def replay_witness(
    design: Design,
    witness: PathLike,
    vcd: PathLike | None,
    stimulus_out: PathLike | None,
    timeout: float,
) -> FormalResult:
    command = design._command("replay") + ["--json", "--witness", os.fspath(witness)]
    if vcd is not None:
        command += ["--vcd", os.fspath(vcd)]
    if stimulus_out is not None:
        command += ["--stimulus-out", os.fspath(stimulus_out)]
    return _result(design, "replay", command, timeout)

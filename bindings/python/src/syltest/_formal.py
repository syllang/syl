"""Formal jobs use the same design selection as interactive simulation."""

from __future__ import annotations

import os
import subprocess
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from time import monotonic
from typing import TYPE_CHECKING, Any, Iterable

from ._channel import Json, parse, same_json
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
        replayed = self._design.replay(witness, vcd=vcd, stimulus_out=stimulus_out)
        if replayed.status == "reproduced" and not same_json(replayed.failure, self.failure):
            raise ProtocolError("the witness reproduced a different failure")
        return replayed


@dataclass(frozen=True, slots=True)
class _Expected:
    """Check the solver's reported plan against what the host actually selected."""

    fields: Json
    streams: list[str]
    reset_cycles: int | None
    out_dir: PathLike | None

    def validate(self, design: Design, report: Json) -> None:
        for name, value in self.fields.items():
            if not same_json(report.get(name), value):
                raise ValueError(f"unexpected {name} in formal report")
        params = report["parameters"]
        if not isinstance(params, dict):
            raise ValueError("invalid design parameters")
        for name, value in design.params.items():
            if not same_json(params[name], value):
                raise ValueError(f"unexpected parameter {name}")
        env = report["environment"]
        if env["hold_valid_and_payload_after_stall"] != sorted(self.streams):
            raise ValueError("unexpected stream assumptions")
        if self.reset_cycles is not None:
            reset = env["synchronous_reset"]
            if not same_json(reset["cycles"] if reset else 0, self.reset_cycles):
                raise ValueError("unexpected reset length")
        if self.out_dir is not None and Path(report["out_dir"]) != Path(self.out_dir):
            raise ValueError("unexpected output directory")
        assertions = report["assertions"]
        if not isinstance(assertions, list) or (not assertions and self.fields["goal"] is None):
            raise ValueError("missing assertions")
        if doc := self.fields["properties"]:
            for prop in doc["properties"]:
                if prop["kind"] == "assert" and "property." + prop["name"] not in assertions:
                    raise ValueError(f"missing assertion {prop['name']}")


def _invoke(
    design: Design, mode: str, command: list[str], deadline: float,
) -> subprocess.CompletedProcess[bytes]:
    try:
        return subprocess.run(
            command, cwd=design.cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=deadline
        )
    except subprocess.TimeoutExpired as exc:
        raise SessionTimeout(f"sylc {mode} exceeded its process deadline") from exc
    except OSError as exc:
        raise SylcError(f"could not start {command[0]}: {exc}") from exc


def _check_instance(design: Design, report: Json, expires: float) -> None:
    if design.instance is None:
        return
    instance = parse((design.cwd / design.instance).read_bytes())
    if report["top"] != instance["top"]:
        # Relocating a single source can change its canonical module path.
        # Only sylc can decide whether this saved instance still selects it.
        command = design._command("inspect") + ["--json"]
        inspected = _invoke(design, "inspect", command, max(0, expires - monotonic()))
        if inspected.returncode != 0:
            reason = inspected.stderr.decode("utf-8", errors="replace").strip()
            raise ValueError(f"could not confirm relocated instance: {reason}")
        selected = parse(inspected.stdout)
        if not same_json(selected["schema_version"], 1) or selected["top"] != report["top"]:
            raise ValueError("unexpected saved instance top")
    if report["mode"] != "replay":
        # Saved instances carry naturals as decimal strings and booleans as booleans.
        params = {
            k: int(v) if isinstance(v, str) else v
            for k, v in instance["parameters"].items()
        }
        if not same_json(report["parameters"], params):
            raise ValueError("unexpected saved instance parameters")


def _result(
    design: Design, mode: str, command: list[str], deadline: float, expected: _Expected | None = None
) -> FormalResult:
    expires = monotonic() + deadline
    proc = _invoke(design, mode, command, deadline)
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
            or not report["top"]
            or (design.top is not None and report["top"] != design.top)
            or status not in failures | {_SUCCESS[mode]}
            or proc.returncode != int(status in failures)
        ):
            raise ValueError("inconsistent mode, design, status or exit code")
        if expected is not None:
            expected.validate(design, report)
        _check_instance(design, report, expires)
        native = report.get("native_replay", {})
        if not isinstance(native, dict):
            raise ValueError("invalid native replay")
        if status == "reproduced" and not isinstance(report["failure"], dict):
            raise ValueError("missing replay observation")
        if native.get("status") == "reproduced" and (
            status != "failed" or not isinstance(native["failure"], dict)
            or not isinstance(native["counterexample"], str)
        ):
            raise ValueError("invalid reproduced counterexample")
        directory = None if mode == "replay" else design.cwd / report["out_dir"]
    except SessionTimeout:
        raise
    except (AttributeError, KeyError, OSError, TypeError, ValueError, ProtocolError) as error:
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
    streams = [assume_stream] if isinstance(assume_stream, str) else list(assume_stream)
    for name in streams:
        command += ["--assume-stream", name]
    text = properties_json(properties, mode) if properties else None
    target = None
    if mode == "cover":
        targets = [p.name for p in properties if p.kind == "cover"]
        if len(targets) + (goal is not None) + (stream is not None) != 1:
            raise ValueError("choose one cover property, goal or stream")
        if goal is not None:
            command += ["--goal", goal]
            target = {"kind": "output_high", "port": goal}
        elif stream is not None:
            command += ["--cover-stream", stream]
            target = {"kind": "stall_then_transfer", "stream": stream}
        else:
            target = {"kind": "property", "name": targets[0]}
    expected = _Expected(
        {
            "depth": depth, "solver": solver, "timeout_seconds": timeout,
            "goal": target, "properties": parse(text.encode()) if text else None,
        },
        streams, reset_cycles, out_dir,
    )
    # sylc enforces the solver timeout itself and reports a distinct timeout verdict.
    deadline = timeout + 30
    if text is None:
        return _result(design, mode, command, deadline, expected)
    with tempfile.TemporaryDirectory(prefix="syltest-") as folder:
        path = Path(folder) / "properties.json"
        path.write_text(text, encoding="utf-8")
        return _result(design, mode, command + ["--properties", str(path)], deadline, expected)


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

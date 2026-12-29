"""Immutable CLI selection. All relative project and output paths use the same cwd."""

from __future__ import annotations

import os
from dataclasses import KW_ONLY, dataclass, field
from pathlib import Path
from types import MappingProxyType
from typing import ContextManager, Iterable, Mapping, TypeAlias

from ._formal import FormalResult, replay_witness, run_job
from ._live import Simulation, replay_session, simulate
from ._properties import Property
from ._record import ReplayReport

PathLike: TypeAlias = str | os.PathLike[str]


def _pairs(flag: str, pairs: Mapping[str, PathLike]) -> list[str]:
    args: list[str] = []
    for key, value in sorted(pairs.items()):
        if not key or "=" in key:
            raise ValueError(f"invalid name for {flag}: {key!r}")
        args.extend([flag, f"{key}={os.fspath(value)}"])
    return args


@dataclass(frozen=True, slots=True)
class Design:
    """One source selection with a named top or a saved concrete instance."""

    source: PathLike | None = None
    top: str | None = None
    _: KW_ONLY
    params: Mapping[str, int] = field(default_factory=dict)
    instance: PathLike | None = None
    manifest: PathLike | None = None
    resources: Mapping[str, PathLike] = field(default_factory=dict)
    std_root: PathLike | None = None
    no_std: bool = False
    cwd: Path = field(default_factory=Path.cwd)
    sylc: PathLike = field(default_factory=lambda: os.environ.get("SYLC", "sylc"))

    def __post_init__(self) -> None:
        if self.instance is not None:
            if self.top is not None or self.params:
                raise ValueError("a saved instance already selects its top and parameters")
        elif not self.top:
            raise ValueError("specify top or instance")
        elif self.source is None and self.manifest is None:
            raise ValueError("specify source or manifest")
        if any(type(n) not in (bool, int) or n < 0 for n in self.params.values()):
            raise ValueError("parameters must be natural numbers or booleans")
        object.__setattr__(self, "params", MappingProxyType(dict(self.params)))
        object.__setattr__(self, "resources", MappingProxyType(dict(self.resources)))
        object.__setattr__(self, "cwd", Path(self.cwd).absolute())

    def _command(self, subcommand: str) -> list[str]:
        command = [os.fspath(self.sylc), subcommand]
        if self.source is not None:
            command.append(os.fspath(self.source))
        if self.top is not None:
            command += ["--top", self.top]
            command += _pairs("--param", {k: str(v).lower() for k, v in self.params.items()})
        if self.instance is not None:
            command += ["--instance", os.fspath(self.instance)]
        if self.manifest is not None:
            command += ["--manifest", os.fspath(self.manifest)]
        if self.no_std:
            command.append("--no-std")
        if self.std_root is not None:
            command += ["--std-root", os.fspath(self.std_root)]
        return command + _pairs("--resource", self.resources)

    def _sim_command(
        self, strict_unique: bool, fail_on_x: bool, mem_init: Mapping[str, PathLike] | None
    ) -> list[str]:
        cmd = self._command("sim") + ["--interactive"]
        if strict_unique:
            cmd.append("--strict-unique")
        if fail_on_x:
            cmd.append("--fail-on-x")
        return cmd + _pairs("--mem-init", mem_init or {})

    def sim(
        self,
        *,
        record: PathLike | None = None,
        timeout: float = 30,
        strict_unique: bool = False,
        fail_on_x: bool = False,
        mem_init: Mapping[str, PathLike] | None = None,
    ) -> ContextManager[Simulation]:
        """Open a fresh four-state session. A nonempty record path must be new."""
        command = self._sim_command(strict_unique, fail_on_x, mem_init)
        path = self.cwd / record if record is not None else None
        return simulate(command, self.cwd, timeout, path)

    def replay_session(
        self,
        record: PathLike,
        *,
        timeout: float = 30,
        strict_unique: bool = False,
        fail_on_x: bool = False,
        mem_init: Mapping[str, PathLike] | None = None,
    ) -> ReplayReport:
        """Re-execute a recorded interactive session and compare all observations."""
        command = self._sim_command(strict_unique, fail_on_x, mem_init)
        return replay_session(command, self.cwd, timeout, self.cwd / record)

    def prove(
        self,
        *properties: Property,
        depth: int = 16,
        solver: str = "yices",
        timeout: int = 60,
        out_dir: PathLike | None = None,
        assume_stream: str | Iterable[str] = (),
        reset_cycles: int | None = None,
    ) -> FormalResult:
        """Run k-induction for design assertions and any supplied properties."""
        return run_job(
            self, "prove", properties, depth, solver, timeout, out_dir, assume_stream, reset_cycles
        )

    def bmc(
        self,
        *properties: Property,
        depth: int = 16,
        solver: str = "yices",
        timeout: int = 60,
        out_dir: PathLike | None = None,
        assume_stream: str | Iterable[str] = (),
        reset_cycles: int | None = None,
    ) -> FormalResult:
        """Check a bounded prefix. Success has status 'bounded'."""
        return run_job(
            self, "bmc", properties, depth, solver, timeout, out_dir, assume_stream, reset_cycles
        )

    def cover(
        self,
        *properties: Property,
        goal: str | None = None,
        stream: str | None = None,
        depth: int = 16,
        solver: str = "yices",
        timeout: int = 60,
        out_dir: PathLike | None = None,
        assume_stream: str | Iterable[str] = (),
        reset_cycles: int | None = None,
    ) -> FormalResult:
        """Find a witness for one cover property, a high output or a stream transfer."""
        return run_job(
            self, "cover", properties, depth, solver, timeout, out_dir, assume_stream, reset_cycles,
            goal, stream,
        )

    def replay(
        self,
        witness: PathLike,
        *,
        vcd: PathLike | None = None,
        stimulus_out: PathLike | None = None,
        timeout: float = 60,
    ) -> FormalResult:
        """Reproduce the first failure in a formal counterexample on the native simulator."""
        return replay_witness(self, witness, vcd, stimulus_out, timeout)

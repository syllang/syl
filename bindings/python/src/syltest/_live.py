"""Cycle-accurate interaction with one concrete design on the reference simulator."""

from __future__ import annotations

from collections.abc import Callable, Iterable, Iterator, Mapping
from contextlib import ExitStack, contextmanager, suppress
from dataclasses import dataclass
from pathlib import Path
from types import MappingProxyType
from typing import Any

from ._channel import Channel, Json
from ._errors import (
    AssertionFailed, Mismatch, ProtocolError, ReplayError, SimulationError, SylcError, WaitTimeout,
)
from ._record import Recorder, ReplayReport, replay
from ._values import Driven, Value, encode


@dataclass(frozen=True, slots=True)
class Port:
    name: str
    width: int
    direction: str
    clock: bool
    reset: str | None


@dataclass(frozen=True, slots=True)
class SignalInfo:
    path: str
    width: int
    kind: str | None
    source: dict[str, Any] | None


def _name(value: Any) -> str:
    if not isinstance(value, str) or not value:
        raise ValueError("signal name must be a nonempty string")
    return value


def _paths(paths: str | Iterable[str]) -> list[str]:
    return [_name(paths)] if isinstance(paths, str) else [_name(path) for path in paths]


def _encode(values: Mapping[str, Driven] | None) -> dict[str, str]:
    if values is None:
        return {}
    return {_name(name): encode(value) for name, value in values.items()}


def _arguments(args: tuple[Any, ...], kwargs: dict[str, Driven]) -> Mapping[str, Driven]:
    if not args and kwargs:
        return kwargs
    if len(args) == 2 and not kwargs:
        return {_name(args[0]): args[1]}
    if len(args) == 1 and isinstance(args[0], Mapping) and not kwargs:
        return args[0]
    raise TypeError("supply name and value, one mapping, or named signal values")


def _ports(ready: Json) -> Mapping[str, Port]:
    if (
        ready.get("event") != "ready"
        or type(ready.get("schema_version")) is not int
        or ready["schema_version"] != 1
    ):
        raise ProtocolError("expected a sylc interactive v1 greeting")
    ports = {}
    try:
        _name(ready["top"])
        for field in ("source_sha256", "memory_sha256"):
            digest = _name(ready[field])
            if len(digest) != 64 or digest.strip("0123456789abcdef"):
                raise ValueError(f"invalid {field}")
        for field in ("strict_unique", "fail_on_x"):
            if type(ready[field]) is not bool:
                raise ValueError(f"invalid {field}")
        if not isinstance(ready["ports"], list):
            raise ValueError("expected ports")
        for row in ready["ports"]:
            name = _name(row["name"])
            if (
                name in ports
                or type(row["width"]) is not int
                or row["width"] <= 0
                or row["direction"] not in ("in", "out", "inout")
                or not isinstance(row["clock"], bool)
                or row["reset"] not in ("high", "low", None)
            ):
                raise ValueError("invalid port")
            ports[name] = Port(name, row["width"], row["direction"], row["clock"], row["reset"])
    except (ValueError, TypeError, KeyError) as exc:
        raise ProtocolError("invalid sylc port description") from exc
    return MappingProxyType(ports)


def _unique(names: Iterable[str], kind: str) -> str:
    choices = list(names)
    if len(choices) != 1:
        raise ValueError(f"expected a single {kind}, found {choices!r}. Select one explicitly")
    return choices[0]


@dataclass(frozen=True, slots=True, eq=False)
class Signal:
    """A path in one simulation. Resolve it explicitly with .info or sample it with .peek()."""

    _sim: Simulation
    path: str

    def __getattr__(self, name: str) -> Signal:
        if name.startswith("_"):
            raise AttributeError(name)
        return self[name]

    def __getitem__(self, name: str) -> Signal:
        return Signal(self._sim, self.path + "." + _name(name))

    def __bool__(self) -> bool:
        raise TypeError("use .peek() to test a signal's value")

    def __eq__(self, other: object) -> bool:
        raise TypeError("use .peek() to compare sampled values")

    @property
    def info(self) -> SignalInfo:
        return self._sim.describe(self.path)

    def poke(self, value: Driven) -> None:
        self._sim.poke(self.path, value)

    def peek(self) -> Value:
        return self._sim.peek(self.path)

    def expect(self, value: Driven) -> None:
        self._sim.expect(self.path, value)

    def wait_until(
        self, value: Driven = 1, *, timeout: int = 100, clock: str | Iterable[str] | None = None
    ) -> int:
        return self._sim.wait_until(self.path, value, timeout=timeout, clock=clock)


class Simulation:
    """An interactive session. Access any path with dut["buffered.head"]."""

    __slots__ = (
        "_channel", "_ports", "_top", "_steps", "_cycle", "_recorder",
        "_logs", "_logs_truncated", "_warnings", "_warnings_truncated", "_aliases", "_linked",
    )

    def __init__(self, channel: Channel, ready: Json):
        self._channel = channel
        self._ports = _ports(ready)
        self._top: str = ready["top"]
        self._steps = self._cycle = 0
        self._recorder: Recorder | None = None
        self._logs: tuple[str, ...] = ()
        self._logs_truncated = False
        self._warnings: tuple[Json, ...] = ()
        self._warnings_truncated = False
        self._aliases: dict[str, str] | None = None
        self._linked: dict[str, str] = {}

    def __getattr__(self, name: str) -> Signal:
        if name.startswith("_"):
            raise AttributeError(name)
        return self[name]

    def __getitem__(self, name: str) -> Signal:
        return Signal(self, _name(name))

    @property
    def logs(self) -> tuple[str, ...]:
        """Messages from the last step transaction, including all repetitions."""
        return self._logs

    @property
    def logs_truncated(self) -> bool:
        return self._logs_truncated

    @property
    def warnings(self) -> tuple[Json, ...]:
        """Nonfatal diagnostics from the last step, including unique-selection overlaps."""
        return self._warnings

    @property
    def warnings_truncated(self) -> bool:
        return self._warnings_truncated

    @property
    def ports(self) -> Mapping[str, Port]:
        return self._ports

    @property
    def top(self) -> str:
        return self._top

    @property
    def cycle(self) -> int:
        """Committed groups containing a rising edge, including reset pulses."""
        return self._cycle

    @property
    def steps(self) -> int:
        """Simulator steps, including settles without an explicit pulse."""
        return self._steps

    def _send(self, request: Json) -> Json:
        reply = self._channel.exchange(request)
        try:
            if type(reply["ok"]) is not bool:
                raise ValueError("invalid status")
            if not reply["ok"]:
                error = reply["error"]
                if (
                    type(reply["terminal"]) is not bool
                    or not all(isinstance(error[key], str) for key in ("phase", "code", "message"))
                    or (error["code"] == "invalid") == reply["terminal"]
                ):
                    raise ValueError("invalid error response")
            if not reply["ok"] or request["op"] in ("step", "peek", "memory"):
                step, cycle = reply["step"], reply["cycle"]
                if type(step) is not int or type(cycle) is not int:
                    raise ValueError("invalid counters")
                if step < self._steps or cycle < self._cycle:
                    raise ValueError("counters decreased")
                if reply["ok"]:
                    count = request.get("repeat", 1) if request["op"] == "step" else 0
                    if step != self._steps + count or (not count and cycle != self._cycle):
                        raise ValueError("unexpected simulator step")
                    if request["op"] == "memory":
                        self._check_memory(request, reply)
                    elif set(reply["values"].keys()) != set(request.get("read", ())):
                        raise ValueError("read selection changed")
                elif not reply["terminal"] and (step != self._steps or cycle != self._cycle):
                    raise ValueError("rejected request advanced time")
                self._steps, self._cycle = step, cycle
            if request["op"] == "step" and (reply["ok"] or reply["terminal"]):
                if not isinstance(reply.get("logs", []), list) or not isinstance(reply.get("warnings", []), list):
                    raise ValueError("expected arrays of simulator diagnostics")
                self._logs = tuple(reply.get("logs", ()))
                self._logs_truncated = reply.get("logs_truncated", False)
                self._warnings = tuple(reply.get("warnings", ()))
                self._warnings_truncated = reply.get("warnings_truncated", False)
                if (
                    not all(isinstance(line, str) for line in self._logs)
                    or not all(isinstance(warning, dict) for warning in self._warnings)
                    or type(self._logs_truncated) is not bool
                    or type(self._warnings_truncated) is not bool
                ):
                    raise ValueError("invalid simulator diagnostics")
            if not reply["ok"] and reply["terminal"]:
                try:
                    self._channel.finish(terminal=True)
                except SylcError as exc:
                    # A malformed ending cannot count as a verified mismatch.
                    # Keep the original DUT observation as the error's cause.
                    raise exc from self._failure(reply)
            if self._recorder is not None:
                self._recorder.observe(request, reply)
        except OSError:
            self._channel.stop()
            raise
        except (AttributeError, KeyError, ValueError, TypeError) as exc:
            self._channel.stop()
            raise ProtocolError(f"invalid interactive reply: {exc}") from exc
        return reply

    def _check_memory(self, request: Json, reply: Json) -> None:
        path = _name(reply["path"])
        canonical = _name(reply["canonical_path"])
        root = self.top + "."
        if (
            not path.startswith(root)
            or request["path"] not in (path, canonical, path.removeprefix(root))
            or type(reply["address"]) is not int
            or reply["address"] != request["address"]
            or type(reply["depth"]) is not int
            or type(reply["width"]) is not int
            or reply["width"] <= 0
            or not isinstance(reply["words"], list)
            or len(reply["words"]) != request.get("count", 1)
            or reply["address"] + len(reply["words"]) > reply["depth"]
            or any(not isinstance(word, str) or len(word) != reply["width"] for word in reply["words"])
        ):
            raise ValueError("unexpected memory range or width")

    def _failure(self, reply: Json) -> SimulationError:
        error = {"assertion": AssertionFailed, "mismatch": Mismatch}.get(
            reply["error"]["code"], SimulationError
        )
        return error(reply, diagnostics=getattr(self._channel, "diagnostics", ""))

    def _call(self, request: Json) -> Json:
        reply = self._send(request)
        if not reply["ok"]:
            raise self._failure(reply)
        return reply

    def _sample(self, request: Json) -> dict[str, Value]:
        reply = self._call(request)
        try:
            return {name: Value(bits) for name, bits in reply["values"].items()}
        except ValueError as exc:
            self._channel.stop()
            raise ProtocolError("invalid four-state sample") from exc

    def _metadata(self, request: Json) -> tuple[list[SignalInfo], int | None]:
        reply = self._call(request)
        try:
            items = []
            for signal in reply["signals"]:
                if type(signal["width"]) is not int or signal["width"] <= 0:
                    raise ValueError("width")
                items.append(
                    SignalInfo(
                        _name(signal["path"]), signal["width"],
                        signal.get("kind"), signal.get("source"),
                    )
                )
            if request["op"] == "describe":
                if len(items) != len(request["paths"]):
                    raise ValueError("wrong number of descriptions")
                return items, None
            cursor = reply["next_offset"]
            if len(items) > request["limit"] or (
                cursor is not None and (type(cursor) is not int or cursor <= request["offset"])
            ):
                raise ValueError("invalid page")
            return items, cursor
        except (ValueError, TypeError, KeyError) as exc:
            self._channel.stop()
            raise ProtocolError("invalid signal metadata") from exc

    def describe(self, path: str) -> SignalInfo:
        """Resolve a signal to its full path and width without running the design."""
        items, _ = self._metadata({"op": "describe", "paths": [_name(path)]})
        return items[0]

    def signals(self, prefix: str = "", *, page_size: int = 128) -> Iterator[SignalInfo]:
        """Iterate exact paths, lazily fetching pages without running the design."""
        if type(page_size) is not int or not 1 <= page_size <= 256:
            raise ValueError("page_size must be an integer in 1..256")
        offset: int | None = 0
        while offset is not None:
            items, offset = self._metadata(
                {"op": "signals", "prefix": prefix, "offset": offset, "limit": page_size}
            )
            yield from items

    def _drives(self, values: Mapping[str, Driven] | None) -> dict[str, str]:
        """Link dotted top-level paths to declared inputs using the server's own names."""
        result = {}
        for name, bits in _encode(values).items():
            if "." in name and name not in self.ports:
                if self._aliases is None:
                    # Never infer a drive target by replacing dots with underscores.
                    ports = [p.name for p in self.ports.values() if p.direction != "out"]
                    aliases: dict[str, str] = {}
                    for start in range(0, len(ports), 128):
                        batch = ports[start : start + 128]
                        descriptions, _ = self._metadata({"op": "describe", "paths": batch})
                        for physical, info in zip(batch, descriptions):
                            aliases[info.path] = physical
                    self._aliases = aliases
                if name not in self._linked:
                    # Ask the same resolver used by peek to reject ambiguous aliases.
                    target = self.describe(name).path
                    if target in self._aliases:
                        self._linked[name] = self._aliases[target]
                name = self._linked.get(name, name)
            if name in result:
                raise ValueError(f"duplicate drive for {name!r}")
            result[name] = bits
        return result

    def transaction(
        self,
        *,
        drive: Mapping[str, Driven] | None = None,
        clocks: str | Iterable[str] = (),
        read: str | Iterable[str] = (),
        expect: Mapping[str, Driven] | None = None,
        repeat: int = 1,
    ) -> dict[str, Value]:
        """Drive together, settle, pulse the clock group and inspect the final settled state."""
        if type(repeat) is not int or not 1 <= repeat <= 100000:
            raise ValueError("repeat must be an integer in 1..100000")
        return self._sample(
            {
                "op": "step",
                "drive": self._drives(drive),
                "clocks": _paths(clocks),
                "read": _paths(read),
                "expect": _encode(expect),
                "repeat": repeat,
            }
        )

    def _clocks(self, clock: str | Iterable[str] | None) -> list[str]:
        if clock is None:
            return [_unique((p.name for p in self.ports.values() if p.clock), "clock")]
        names = _paths(clock)
        if not names:
            raise ValueError("step requires clocks. Use transaction() to settle without a pulse")
        return names

    def step(
        self,
        n: int = 1,
        *,
        clock: str | Iterable[str] | None = None,
        drive: Mapping[str, Driven] | None = None,
        read: str | Iterable[str] = (),
        expect: Mapping[str, Driven] | None = None,
    ) -> dict[str, Value]:
        """Pulse one clock or a simultaneous group n times, sampling only after the last pulse."""
        return self.transaction(
            drive=drive, clocks=self._clocks(clock), read=read, expect=expect, repeat=n
        )

    def reset(
        self,
        cycles: int = 1,
        *,
        signal: str | None = None,
        clock: str | Iterable[str] | None = None,
        drive: Mapping[str, Driven] | None = None,
    ) -> None:
        """Assert then release the selected reset. Use cycles=0 for two clock-free settles."""
        if type(cycles) is not int or not 0 <= cycles <= 100000:
            raise ValueError("reset cycles must be an integer in 0..100000")
        resets = {p.name: p.reset for p in self.ports.values() if p.reset is not None}
        if signal is None:
            signal = _unique(resets, "reset")
        if signal not in resets:
            raise ValueError(f"{signal!r} is not a reset")
        values = dict(drive or {})
        if signal in values:
            raise ValueError(f"conflicting drive for reset {signal!r}")
        active = resets[signal] == "high"
        values[signal] = active
        if cycles == 0:
            if clock is not None and _paths(clock):
                raise ValueError("reset(cycles=0) requires an empty clock group")
            self.transaction(drive=values)
        else:
            self.step(cycles, clock=clock, drive=values)
        self.poke(signal, not active)

    def poke(self, *args: Any, **signals: Driven) -> None:
        """Drive one name/value pair or simultaneous named inputs, then settle."""
        self.transaction(drive=_arguments(args, signals))

    def expect(self, *args: Any, **signals: Driven) -> None:
        """Check one name/value pair or simultaneous named expectations after settling."""
        self.transaction(expect=_arguments(args, signals))

    def read(self, *paths: str) -> dict[str, Value]:
        """Read a coherent sample, settling once on a new session."""
        if not self.steps:
            return self.transaction(read=paths)
        return self._sample({"op": "peek", "read": _paths(paths)})

    def peek(self, path: str) -> Value:
        return self.read(path)[path]

    def read_memory(self, path: str, address: int, count: int) -> list[Value]:
        """Read consecutive memory words, including the initial image before any settle."""
        _name(path)
        if type(address) is not int or not 0 <= address < 2**32:
            raise ValueError("address must be an unsigned 32-bit word index")
        if type(count) is not int or not 1 <= count <= 256:
            raise ValueError("count must be an integer in 1..256")
        reply = self._call({"op": "memory", "path": path, "address": address, "count": count})
        try:
            return [Value(word) for word in reply["words"]]
        except ValueError as exc:
            self._channel.stop()
            raise ProtocolError("invalid four-state memory word") from exc

    def memory(self, path: str, address: int) -> Value:
        """Read one word by memory path and zero-based word index."""
        return self.read_memory(path, address, 1)[0]

    def wait_until(
        self,
        condition: str | Callable[[Simulation], bool],
        value: Driven = 1,
        *,
        timeout: int = 100,
        clock: str | Iterable[str] | None = None,
    ) -> int:
        """Check now and after each pulse. Return the number of pulses or raise WaitTimeout."""
        if type(timeout) is not int or timeout < 0:
            raise ValueError("timeout must be a nonnegative pulse count")
        selected = _paths(clock) if clock is not None else None
        if callable(condition):
            predicate = condition
            label = getattr(condition, "__name__", "predicate")
        else:
            name = _name(condition)
            bits = encode(value)
            label = f"{name} == {bits}"

            def predicate(sim: Simulation) -> bool:
                current = sim.peek(name)
                if len(bits) > current.width or (bits.strip("01") and len(bits) != current.width):
                    raise ValueError(f"expected value does not fit {name}")
                return current.bits == bits.zfill(current.width)

        for count in range(timeout + 1):
            if predicate(self):
                return count
            if count < timeout:
                self.step(clock=selected)
        raise WaitTimeout(f"{label} unmet after {timeout} pulses at cycle {self.cycle}")


@contextmanager
def _session(
    command: list[str], cwd: Path, timeout: float, record: Path | None = None
) -> Iterator[tuple[Simulation, Json]]:
    with ExitStack() as stack:
        channel = Channel(command, cwd, timeout)
        stack.callback(channel.stop)
        ready = channel.exchange(None)
        header = {"schema_version": 1, "kind": "syltest.session", "ready": ready}
        sim = Simulation(channel, ready)
        log = None
        if record is not None:
            file = stack.enter_context(record.open("x", encoding="utf-8", newline="\n"))
            log = Recorder(file, header)
            sim._recorder = log
        def finish() -> None:
            # A caught transport error leaves the channel closed and the file incomplete.
            # A verified terminal response already wrote its end marker in Recorder.observe.
            if not channel.closed:
                channel.close()
                if log is not None:
                    log.finish()

        try:
            yield sim, header
        except BaseException:
            # Keep the host failure even if a graceful close also fails.
            with suppress(Exception):
                finish()
            raise
        else:
            finish()


@contextmanager
def simulate(
    command: list[str], cwd: Path, timeout: float, record: Path | None
) -> Iterator[Simulation]:
    with _session(command, cwd, timeout, record) as (sim, _):
        yield sim


def replay_session(
    command: list[str], cwd: Path, timeout: float, record: Path
) -> ReplayReport:
    try:
        with _session(command, cwd, timeout) as (sim, header):
            return replay(record, header, sim._send)
    except SylcError as exc:
        raise ReplayError(f"recording could not be verified: {exc}") from exc

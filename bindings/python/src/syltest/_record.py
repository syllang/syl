"""Streaming records for a single configuration and its observations."""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any, BinaryIO, Callable, TextIO

from ._channel import Json, parse
from ._errors import ProtocolError, ReplayError


@dataclass(frozen=True, slots=True)
class ReplayReport:
    """All recorded replies matched. A nonempty failure was reproduced as recorded."""

    requests: int
    steps: int
    cycle: int
    failure: dict[str, Any] | None


class Recorder:
    def __init__(self, file: TextIO, header: Json):
        self._file = file
        self._count = 0
        self._write(header)

    def _write(self, obj: Json) -> None:
        self._file.write(json.dumps(obj, separators=(",", ":")) + "\n")
        self._file.flush()

    def observe(self, request: Json, reply: Json) -> None:
        # A preflight rejection leaves no state behind.
        if reply.get("ok") or reply.get("terminal"):
            self._write({"request": request, "reply": reply})
            self._count += 1
            if not reply["ok"]:
                # The engine ended here, regardless of how the host handles the failure.
                self.finish()

    def finish(self) -> None:
        self._write({"end": self._count})


def _row(stream: BinaryIO) -> Json:
    line = stream.readline(64 * 1024 * 1024)
    if not line.endswith(b"\n"):
        raise ReplayError("incomplete or oversized recording row")
    return parse(line)


def _same(a: Json, b: Json) -> bool:
    # Ordinary Python equality treats true and 1 (and false and 0) as equal.
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def replay(path: Path, header: Json, send: Callable[[Json], Json]) -> ReplayReport:
    """Do not infer completion from a matching prefix of a truncated file."""
    count = step = cycle = 0
    failure = None
    with path.open("rb") as stream:
        try:
            if not _same(_row(stream), header):
                raise ReplayError("recording and selected design differ")
            while True:
                row = _row(stream)
                if "end" in row:
                    if not _same(row, {"end": count}) or stream.read(1):
                        raise ReplayError("unexpected recording length")
                    return ReplayReport(count, step, cycle, failure)
                request = row.get("request")
                if (
                    failure is not None
                    or row.keys() != {"request", "reply"}
                    or not isinstance(row["reply"], dict)
                    or not isinstance(request, dict)
                    or request.get("op") not in ("step", "peek", "describe", "signals", "memory")
                ):
                    raise ReplayError(f"invalid recorded request {count + 1}")
                reply = send(request)
                count += 1
                if not _same(reply, row["reply"]) or not (reply.get("ok") or reply.get("terminal")):
                    raise ReplayError(
                        f"diverged at request {count}: expected {row.get('reply')!r}, got {reply!r}"
                    )
                step, cycle = reply.get("step", step), reply.get("cycle", cycle)
                if reply.get("terminal"):
                    failure = reply["error"]
        except (ProtocolError, ValueError, RecursionError) as exc:
            raise ReplayError(f"invalid protocol or recording near request {count + 1}") from exc

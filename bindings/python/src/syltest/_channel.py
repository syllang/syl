"""Single-flight transport. Any lost reply ends the session, with no automatic retries."""

from __future__ import annotations

import json
import math
import os
import signal
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor, TimeoutError as FutureTimeout
from contextlib import suppress
from pathlib import Path
from threading import get_ident
from time import monotonic
from typing import Any

from ._errors import ProtocolError, SessionTimeout, SylcError

Json = dict[str, Any]


def _object(pairs: list[tuple[str, Any]]) -> Json:
    result: Json = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate key {key!r}")
        result[key] = value
    return result


def _nonfinite(number: str) -> None:
    raise ValueError(f"invalid JSON number {number}")


def parse(data: bytes) -> Json:
    try:
        obj = json.loads(data.decode("utf-8"), object_pairs_hook=_object, parse_constant=_nonfinite)
    except (ValueError, RecursionError) as error:
        raise ProtocolError(f"invalid JSON from sylc: {error}") from error
    if not isinstance(obj, dict):
        raise ProtocolError("expected a JSON object from sylc")
    return obj


def same_json(a: Any, b: Any) -> bool:
    """Compare JSON values precisely, including booleans versus numbers."""
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


class Channel:
    """Own a single child, its two pipes and a dedicated worker for bounded IO."""

    def __init__(self, command: list[str], cwd: Path, timeout: float):
        if timeout <= 0 or not math.isfinite(timeout):
            raise ValueError("timeout must be positive and finite")
        self._timeout = timeout
        self._owner = get_ident()
        self._stderr = tempfile.TemporaryFile()
        try:
            self._proc = subprocess.Popen(
                command,
                cwd=cwd,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=self._stderr,
                # A launcher may have a child sharing the pipes. Stop the whole
                # simulator group on a timeout so a pending read can complete.
                start_new_session=os.name == "posix",
            )
        except OSError as exc:
            self._stderr.close()
            raise SylcError(f"could not start {command[0]}: {exc}") from exc
        # Queueing an operation and waiting covers both writing and reading a line
        # on platforms where selectors cannot wait on a child pipe.
        self._worker = ThreadPoolExecutor(max_workers=1, thread_name_prefix="syltest")
        self.closed = False

    def _line(self, request: bytes | None) -> bytes:
        assert self._proc.stdin is not None and self._proc.stdout is not None
        if request is not None:
            self._proc.stdin.write(request)
            self._proc.stdin.flush()
        return self._proc.stdout.readline(32 * 1024 * 1024)

    def exchange(self, request: Json | None) -> Json:
        if self.closed:
            raise SylcError("the simulation has ended")
        if get_ident() != self._owner:
            raise SylcError("control a session from its owning thread")
        line = None
        if request is not None:
            line = json.dumps(
                request, separators=(",", ":"), allow_nan=False, ensure_ascii=False
            ).encode("utf-8") + b"\n"
            if len(line) > 1024 * 1024 + 1:
                raise ValueError("request exceeds 1 MiB")
        try:
            self._deadline = monotonic() + self._timeout
            data = self._worker.submit(self._line, line).result(self._timeout)
            if not data:
                raise EOFError("sylc exited before sending a response")
            if not data.endswith(b"\n"):
                raise ProtocolError("incomplete or oversized response from sylc")
            return parse(data)
        except FutureTimeout as exc:
            self.stop()
            raise SessionTimeout(f"sylc did not reply within {self._timeout:g}s") from exc
        except (OSError, EOFError) as exc:
            self.stop(graceful=True)
            raise SylcError(
                str(exc), diagnostics=self.diagnostics, exit_code=self._proc.returncode
            ) from exc
        except BaseException:
            self.stop()
            raise

    def stop(self, *, graceful: bool = False) -> None:
        if self.closed:
            return
        self.closed = True
        if graceful:
            with suppress(subprocess.TimeoutExpired):
                self._proc.wait(timeout=min(1, self._timeout))
        if self._proc.returncode is None:
            if os.name == "posix":
                with suppress(ProcessLookupError):
                    os.killpg(self._proc.pid, signal.SIGKILL)
            else:
                self._proc.kill()
            self._proc.wait()
        self._worker.shutdown()
        for pipe in (self._proc.stdin, self._proc.stdout):
            if pipe is not None:
                with suppress(OSError):
                    pipe.close()
        self._stderr.seek(max(0, self._stderr.tell() - 65536))
        self.diagnostics = self._stderr.read().decode("utf-8", errors="replace")
        self._stderr.close()

    def finish(self, *, terminal: bool) -> None:
        """The last exchange includes exactly one reply, EOF and the expected exit."""
        assert self._proc.stdout is not None
        expected = 1 if terminal else 0
        try:
            # Read even a single trailing byte, including buffered output from
            # the same write as the final reply. EOF may precede process exit.
            read = self._worker.submit(self._proc.stdout.read, 1)
            if read.result(self._deadline - monotonic()):
                self.stop()
                raise ProtocolError(
                    "unexpected output after final reply",
                    diagnostics=self.diagnostics, exit_code=self._proc.returncode,
                )
            status = self._proc.wait(timeout=self._deadline - monotonic())
        except (FutureTimeout, subprocess.TimeoutExpired) as exc:
            self.stop()
            raise SessionTimeout(
                f"sylc did not finish within {self._timeout:g}s",
                diagnostics=self.diagnostics, exit_code=self._proc.returncode,
            ) from exc
        except OSError as exc:
            self.stop()
            raise SylcError(
                f"failed to finish the session: {exc}",
                diagnostics=self.diagnostics, exit_code=self._proc.returncode,
            ) from exc
        finally:
            self.stop()
        if status != expected:
            raise ProtocolError(
                f"unexpected sylc exit status {status}, expected {expected}",
                diagnostics=self.diagnostics, exit_code=status,
            )

    def close(self) -> None:
        if not self.closed:
            if self.exchange({"op": "close"}).get("ok") is not True:
                self.stop()
                raise ProtocolError("sylc refused to close the session")
            self.finish(terminal=False)

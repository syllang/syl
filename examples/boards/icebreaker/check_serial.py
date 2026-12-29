#!/usr/bin/env python3
"""Verify 115200 8N1 records from IcebreakerLogger or a raw binary capture."""

import argparse
import contextlib
import itertools
import math
import os
import select
import sys
import time


@contextlib.contextmanager
def serial_port(path):
    """Open a POSIX serial device read-only and restore the line settings."""
    import termios

    fd = os.open(path, os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        saved = termios.tcgetattr(fd)
        raw = termios.tcgetattr(fd)
        raw[0] = raw[1] = raw[3] = 0
        raw[2] = termios.CS8 | termios.CLOCAL | termios.CREAD
        raw[4] = raw[5] = termios.B115200
        raw[6][termios.VMIN] = 1
        raw[6][termios.VTIME] = 0
        termios.tcsetattr(fd, termios.TCSAFLUSH, raw)
        try:
            yield fd
        finally:
            termios.tcsetattr(fd, termios.TCSANOW, saved)
    except termios.error as exc:
        raise OSError(f"{path} serial configuration failed ({exc})") from exc
    finally:
        os.close(fd)


def serial_blocks(fd, timeout):
    deadline = time.monotonic() + timeout
    while True:
        wait = deadline - time.monotonic()
        if wait <= 0 or not select.select([fd], [], [], wait)[0]:
            raise TimeoutError("serial read timed out")
        chunk = os.read(fd, 4096)
        if not chunk:
            raise OSError("serial device disconnected")
        yield chunk


def check_records(blocks, count, start=None, live=False):
    """Allow an initial partial record only on a live connection."""
    stream = itertools.chain.from_iterable(blocks)
    if live:
        # Attach at any byte boundary. After the first header, never skip a
        # missing or corrupt byte to find a later valid record.
        previous = None
        for byte in itertools.islice(stream, 5):
            if previous == ord("S") and byte == ord("Y"):
                break
            previous = byte
        else:
            raise ValueError("no SY header within one record of connecting")

    first = start
    for index in range(count):
        if index or not live:
            header = bytes(itertools.islice(stream, 2))
            if header != b"SY":
                raise ValueError(f"record {index} expected SY header, got {header!r}")
        pair = bytes(itertools.islice(stream, 2))
        if len(pair) != 2:
            raise ValueError(f"record {index} truncated")
        sequence, inverse = pair
        if first is None:
            first = sequence
        expected = (first + index) & 0xff
        if sequence != expected:
            raise ValueError(f"record {index} expected sequence {expected}, got {sequence}")
        if inverse != (sequence ^ 0xff):
            raise ValueError(f"record {index} has a bad complement")
    if not live and next(stream, None) is not None:
        raise ValueError(f"extra bytes after {count} records")
    return first


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--port", help="POSIX device for the FTDI UART channel")
    source.add_argument("--capture", help="binary file with exactly --records complete records")
    parser.add_argument("--records", type=int, default=512, help="records to check (default 512)")
    parser.add_argument("--start", type=int, help="expected first sequence (0 after reset)")
    parser.add_argument("--timeout", type=float, default=3.0, help="total live read timeout in seconds")
    args = parser.parse_args()
    if args.records < 1:
        parser.error("--records must be positive")
    if args.start is not None and not 0 <= args.start <= 255:
        parser.error("--start must be in 0..255")
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("--timeout must be finite and positive")
    try:
        if args.port is not None:
            with serial_port(args.port) as fd:
                blocks = serial_blocks(fd, args.timeout)
                first = check_records(blocks, args.records, args.start, live=True)
        else:
            with open(args.capture, "rb") as capture:
                blocks = iter(lambda: capture.read(4096), b"")
                first = check_records(blocks, args.records, args.start)
    except (OSError, ValueError, ImportError, OverflowError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    print(f"PASS IcebreakerLogger {args.records} records starting at sequence {first}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

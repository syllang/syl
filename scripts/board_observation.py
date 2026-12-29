"""Collect and validate iCEBreaker reset observations independently of simulation."""

import math
import re
import shutil
import sys
from datetime import UTC, datetime

from board_results import (
    ICE,
    RECORDS,
    SERIAL,
    canonical,
    check_digest,
    check_records,
    digest,
    directory,
    read_json,
    regular,
    require,
)
from check_serial import serial_blocks, serial_port

EVENTS = ("power-on", "button-release")


def timestamp(text):
    require(isinstance(text, str) and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T"
            r"[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,6})?Z", text),
            "use an observation time in UTC, e.g. 2026-12-01T12:01:00Z")
    return datetime.fromisoformat(text)


def check_id(value):
    require(isinstance(value, str) and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,95}", value),
            "use a distinct board identifier containing letters, digits, '.', '_' or '-'")


def collect(port, timeout):
    require(math.isfinite(timeout) and timeout > 0, "timeout must be positive and finite")
    data = bytearray()
    with serial_port(port) as fd:
        print("Receiver armed. Trigger the declared reset now.", file=sys.stderr, flush=True)
        try:
            for chunk in serial_blocks(fd, timeout):
                data.extend(chunk[:4 * RECORDS - len(data)])
                if len(data) == 4 * RECORDS:
                    break
        except TimeoutError:
            # Preserve the partial stream. Rechecking it must report the failed reset.
            pass
    return bytes(data)


def capture(args, dest):
    check_id(args.board_id)
    image = digest(args.image)
    uart = dest / "uart.bin"
    if args.raw is not None:
        require(args.observed_at is not None, "--raw needs --observed-at")
        timestamp(args.observed_at)
        shutil.copyfile(regular(args.raw), uart)
        observed_at = args.observed_at
    else:
        require(args.observed_at is None, "live capture uses the receiver arming time")
        observed_at = datetime.now(UTC).isoformat().replace("+00:00", "Z")
        uart.write_bytes(collect(args.port, args.timeout))
    record = {
        "schema_version": 1, "target": ICE, "board_id": args.board_id, "trigger": args.trigger,
        "observed_at": observed_at, "origin": "operator" if args.operator else "fixture",
        "receiver": "file" if args.raw is not None else "serial", "uart": SERIAL,
        "image_sha256": image, "uart_sha256": digest(uart),
    }
    (dest / "capture.json").write_text(canonical(record), encoding="utf-8")
    return read_capture(dest)


def read_capture(path):
    directory(path, ("capture.json", "uart.bin"))
    record = read_json(path / "capture.json")
    require(set(record) == {"schema_version", "target", "board_id", "trigger", "observed_at",
                            "origin", "receiver", "uart", "image_sha256", "uart_sha256"},
            "unexpected or missing capture fields")
    require(type(record["schema_version"]) is int and record["schema_version"] == 1
            and record["target"] == ICE and canonical(record["uart"]) == canonical(SERIAL),
            "expected an iCEBreaker 115200 8N1 capture")
    require(record["trigger"] in EVENTS and record["origin"] in ("operator", "fixture")
            and record["receiver"] in ("serial", "file"), "unknown capture source or trigger")
    check_id(record["board_id"])
    timestamp(record["observed_at"])
    check_digest(record["image_sha256"])
    uart = path / "uart.bin"
    require(digest(uart) == record["uart_sha256"], f"UART digest mismatch in {path}")
    issue = None
    with uart.open("rb") as stream:
        try:
            check_records(iter(lambda: stream.read(4096), b""), RECORDS, start=0)
        except ValueError as error:
            issue = str(error)
    return {**record, "capture_sha256": digest(path / "capture.json"),
            "received_bytes": uart.stat().st_size, "serial_error": issue}


def observations(target, records, image):
    # A byte stream alone cannot prove its physical origin or the reset event.
    # Keep fixtures unverified even when every byte matches the protocol.
    if not records:
        return {"status": "unverified", "records": []}
    require(target == ICE, "ECP5 has package-only constraints and no board")
    require(all(item["image_sha256"] == image for item in records),
            "the observed image differs from the routed bitstream")
    require(len({item["board_id"] for item in records}) == 1, "use one report per physical board")
    require(len({item["origin"] for item in records}) == 1, "cannot mix fixtures and operator data")
    require(len({timestamp(item["observed_at"]) for item in records}) == len(records),
            "repeated observation time")
    status = "unverified"
    if records[0]["origin"] == "operator":
        if any(item["serial_error"] for item in records):
            status = "operator_reported_failure"
        elif {item["trigger"] for item in records} == set(EVENTS):
            status = "operator_reported_pass"
        else:
            status = "incomplete"
    return {"status": status, "records": records}

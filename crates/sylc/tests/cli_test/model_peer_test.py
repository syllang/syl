"""Fault injection and request recorder for the CLI integration tests."""

import json
import os
import sys
import time
from pathlib import Path


def run(mode):
    for seq, line in enumerate(sys.stdin):
        request = json.loads(line)
        assert request["version"] == 1 and request["seq"] == seq
        op = request["op"]
        reply = {"version": 1, "seq": seq, "outputs": {}}
        if seq == 0:
            assert op == "init"
            log = Path(request["path"] + ".jsonl")
            ports = request["ports"]
            if "q" in ports:
                q = "x" * ports["q"]["width"]
        with log.open("a") as output:
            output.write(line)
        if op in ("init", "finish") and mode == f"bad_{op}":
            reply["outputs"]["y"] = "0"
        if op == "eval":
            inputs = request["inputs"]
            if mode in ("flop", "broken", "rom"):
                if request["clock_changes"].get("clk") == {"from": "0", "to": "1"}:
                    if mode == "rom":
                        words = (0x11, 0xAA, 0x55, 0x44)
                        q = format(words[int(inputs["addr"], 2)], "08b")
                    else:
                        q = inputs["d"]
                if mode == "broken" and request["sample"]["time"] == 4:
                    q = "z"
                reply["outputs"] = {"q": q}
            elif mode == "pad_reference":
                pin = inputs["pad"]
                if inputs["en"] == "1":
                    pin = "1" if pin in ("1", "z") else "x"
                reply["outputs"] = {"pad": pin}
            elif mode == "bad_pad":
                reply["outputs"] = {"pad": inputs["pad"]}
            elif mode == "pad":
                reply["outputs"] = {"pad": "1" if inputs["en"] == "1" else "z"}
            elif mode == "clock_echo":
                reply["outputs"] = {"y": inputs["clk"]}
            elif mode == "bad_seq":
                reply["seq"] += 1
            elif mode == "bad_version":
                reply["version"] += 1
            elif mode == "bad_field":
                reply["unexpected"] = True
            elif mode == "null":
                reply["outputs"] = None
            elif mode == "error":
                reply = {"version": 1, "seq": seq, "error": "bad vector"}
            elif mode == "array":
                print('[1,1,{"y":"0"},null]', flush=True)
                return
            elif mode == "invalid":
                print("bad reply", flush=True)
                return
            elif mode == "duplicate":
                print('{"version":1,"seq":1,"outputs":{"y":"1","y":"0"}}', flush=True)
                return
            elif mode == "oversized":
                print("x" * (8 * 1024 * 1024), flush=True)
                return
            elif mode == "partial":
                print(json.dumps(reply), end="", flush=True)
                return
            elif mode == "crash":
                print("early exit" + "!" * 100000, file=sys.stderr)
                sys.exit(17)
            elif mode == "stall":
                time.sleep(30)
            elif mode != "missing":
                reply["outputs"] = {
                    "extra": {"y": "0", "d": "1"},
                    "short": {"y": ""},
                    "wide": {"y": "10"},
                    "digit": {"y": "?"},
                    "type": {"y": 1},
                }.get(mode, {"y": inputs.get("d", "0")})
        print(json.dumps(reply), flush=True)
        if mode == "block_write" and op == "init":
            time.sleep(30)
        if op == "finish":
            if mode == "bad_exit":
                sys.exit(23)
            if mode == "hang":
                # A valid final reply and stdout EOF are insufficient without exit.
                os.close(sys.stdout.fileno())
                time.sleep(30)
            if mode == "trailing":
                print("trailing stdout")
            return


if __name__ == "__main__":
    run(Path(__file__).stem)

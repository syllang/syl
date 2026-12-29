"""Independent reference for the 32-word producer and two-slot skid buffer."""

import json
import sys
from collections import deque


def serve():
    words = deque()
    next_word = 0
    head, valid = "x" * 8, "x"
    for seq, line in enumerate(sys.stdin):
        request = json.loads(line)
        assert request["version"] == 1 and request["seq"] == seq
        outputs = {}
        op = request["op"]
        if op == "init":
            assert seq == 0 and request["role"] == "reference"
            assert request["module"][-1] == "Checked"
        elif op == "eval":
            pins = request["inputs"]
            if request["clock_changes"].get("clk") == {"from": "0", "to": "1"}:
                if pins["rst"] == "1":
                    words.clear()
                    head = "0" * 8
                    next_word = 0
                else:
                    assert pins["rst"] == "0" and pins["down_ready"] in ("0", "1")
                    # Acceptance depends on the occupancy before the edge.
                    accept = len(words) < 2 and next_word < 32
                    if words and pins["down_ready"] == "1":
                        words.popleft()
                    if accept:
                        if next_word < 8:
                            words.append((0x55, 0xAA)[next_word % 2])
                        else:
                            words.append(next_word)
                        next_word += 1
                    if words:
                        head = format(words[0], "08b")
                valid = "1" if words else "0"
            outputs = {"down_valid": valid, "down_payload": head}
        else:
            assert op == "finish"
        print(json.dumps({"version": 1, "seq": seq, "outputs": outputs}), flush=True)
        if op == "finish":
            return


if __name__ == "__main__":
    serve()

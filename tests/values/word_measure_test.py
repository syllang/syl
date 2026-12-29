"""Run under Python -I -S so the measured child inherits minimal memory."""

import os
import signal
import sys
import time


def main():
    if len(sys.argv) < 2:
        sys.exit("Expected a compiler path and arguments")
    # On Linux the peak RSS from wait4 includes memory inherited before exec.
    # Fork this small interpreter separately from the workload generator.
    start = time.perf_counter_ns()
    pid = os.fork()
    if pid == 0:
        signal.alarm(60)
        os.execv(sys.argv[1], sys.argv[1:])
    _, status, usage = os.wait4(pid, 0)
    elapsed = time.perf_counter_ns() - start
    code = os.waitstatus_to_exitcode(status)
    if code:
        reason = "timed out" if code == -signal.SIGALRM else f"exited {code}"
        print(f"{sys.argv[1]} {reason}", file=sys.stderr)
        return 1
    scale = 1 if sys.platform == "darwin" else 1024
    print(f"wall_ns={elapsed} peak_rss_bytes={usage.ru_maxrss * scale}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

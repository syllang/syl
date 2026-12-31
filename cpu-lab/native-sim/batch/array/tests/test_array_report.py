"""Independent, read-only replay of the LaneArray study report."""
import hashlib
import json
from pathlib import Path
import sys

MASK = (1 << 64) - 1
PAYLOAD = (1 << 41) - 1
WIDTHS = (1, 128, 656, 16, 16, 48)


def t3(seed, lane, edge, slot):
    z = (seed + (lane << 32) + edge + 0x9E3779B97F4A7C15 * (slot + 1)) & MASK
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK
    return z ^ (z >> 31)


def frame(seed, lane, edge, bases):
    words = []
    for base, width in zip(bases, WIDTHS, strict=True):
        count = (width + 63) // 64
        value = sum(t3(seed, lane, edge, base + w) << (64 * w) for w in range(count))
        words.append(value & ((1 << width) - 1))
    words[0] = int(edge == 1)
    return words


def expect(seed, lane, cycles, bases):
    held = [None] * 16
    for edge in range(1, cycles + 1):
        reset, ids, data, valid, ready, _ = frame(seed, lane, edge, bases)
        for channel in range(16):
            vin = (valid >> channel) & 1
            rout = (ready >> channel) & 1
            if reset:
                held[channel] = None
                continue
            full = held[channel] is not None
            push = vin and (not full or rout)
            pop = (full or vin) and rout
            if push and (full or not pop):
                held[channel] = (data >> (41 * channel)) & PAYLOAD
            elif pop and not push:
                held[channel] = None
    packed = vout = rin = 0
    for channel, retained in enumerate(held):
        full = retained is not None
        payload = retained if full else (data >> (41 * channel)) & PAYLOAD
        tag = (ids >> (8 * channel)) & 255
        result = (((payload >> 9) + 1) & 0xFFFFFFFF) << 9 | tag << 1 | (payload & 1)
        packed |= result << (41 * channel)
        vout |= int(full or ((valid >> channel) & 1)) << channel
        rin |= int(not full or ((ready >> channel) & 1)) << channel
    return [(packed >> (64 * w)) & MASK for w in range(11)] + [vout, rin]


def need(condition, message):
    if not condition:
        raise ValueError(message)


def verify(path):
    rows = [json.loads(line) for line in (path / "report.ndjson").read_text().splitlines()]

    def one(kind, **keys):
        matches = [r for r in rows if r["kind"] == kind
                   and all(r.get(k) == v for k, v in keys.items())]
        need(len(matches) == 1, f"{kind} {keys}: expected one record, got {len(matches)}")
        return matches[0]

    m = one("manifest")
    need(m["model"] == "LaneArray-N16-W32" and m["generator"] == "T3", "wrong model")
    need(one("result")["status"] == "pass", "missing a complete passing result")
    seed, cycles, sizes = (m[key] for key in ("seed", "cycles", "batches"))
    need(sizes[:3] == [1, 16, 256] and 257 <= sizes[-1] <= 1024, "unexpected batch")
    planned = {n - 1: 2 + i * (cycles - 2) // 3 for i, n in enumerate(sizes)}
    schedule = one("schedule")
    need(schedule["events"] == [list(pair) for pair in planned.items()], "unexpected mutation schedule")
    bases = schedule["input_bases"]
    out_bases = schedule["cuda_output_word_bases"]
    need(len(bases) == 6 and len(out_bases) == 4, "invalid port layout")
    need(sorted([base + w for base, words in zip(out_bases, (11, 1, 1, 1)) for w in range(words)])
         == list(range(14)), "invalid output layout")
    keys = [t3(seed, lane, edge, bases[-1]) & ((1 << 48) - 1) for lane, edge in planned.items()]
    need(keys == schedule["keys"] and len(set(keys)) == 4, "mutation keys differ")
    collisions = [(lane, edge) for lane in range(sizes[-1]) for edge in range(2, cycles + 1)
                  if t3(seed, lane, edge, bases[-1]) & ((1 << 48) - 1) in keys]
    need(collisions == list(planned.items()), "marker collision in replayed inputs")
    engines = ["scalar"]
    if m["mode"] != "cuda":
        engines += ["batch_cpu", "fast_batch_cpu"]
    if m["mode"] != "cpu":
        engines += ["cuda"]
    lanes = {}
    for row in (r for r in rows if r["kind"] == "trace_lane"):
        key = tuple(row[k] for k in ("batch", "mutated", "engine", "lane"))
        need(key not in lanes, f"duplicate lane {key}")
        lanes[key] = row
    payload = [expect(seed, lane, cycles, bases) for lane in range(sizes[-1])]
    slots = [out_bases[0] + i for i in range(11)] + out_bases[1:]
    for batch in sizes:
        for mutated in (False, True):
            variant = "mutant" if mutated else "control"
            source = one("variant_source", mutated=mutated)["source"]
            need(source["top"] == "LaneArray" and source["parameters"] == ["W=32", "N=16"],
                 "expected direct LaneArray top with fixed dimensions")
            for file, key in (("lane_array.syl", "source_sha256"), ("std/stream.syl", "stream_sha256")):
                need(hashlib.sha256((path / variant / file).read_bytes()).hexdigest() == source[key],
                     f"{variant}/{file}: source hash mismatch")
            digest = 0
            for lane, visible in enumerate(payload[:batch]):
                marker = int(mutated and planned.get(lane) == cycles)
                digest += sum(v * (2 * (slot * batch + lane) + 1)
                              for v, slot in zip([*visible, marker], slots, strict=True))
            digest &= MASK
            for engine in engines:
                detected, available, edges = [], [], []
                for lane in range(batch):
                    row = lanes.pop((batch, mutated, engine, lane))
                    expected = planned.get(lane) if mutated else None
                    marker = row["first_marker"]
                    need(row["first_error"] is None and row["expected_marker_edge"] == expected,
                         f"bad conformance {engine}/{batch}/{lane}")
                    if expected is None:
                        need(marker is None, "unexpected lane marker")
                        continue
                    need(marker["edge"] == expected and marker["actual"] == 1
                         and 0 <= marker["sample_available_ns"] <= marker["detected_ns"], "marker mismatch")
                    detected.append(marker["detected_ns"])
                    available.append(marker["sample_available_ns"])
                    edges.append(expected)
                key = dict(batch=batch, mutated=mutated, engine=engine)
                summary = one("trace_summary", **key)
                need(summary["status"] == "pass"
                     and summary["earliest_marker_edge"] == min(edges, default=None)
                     and summary["latest_marker_edge"] == max(edges, default=None)
                     and summary["slowest_first_marker_detected_ns"] == max(detected, default=None)
                     and summary["slowest_first_marker_sample_available_ns"] == max(available, default=None),
                     "bad trace summary")
                if m["mode"] == "cuda" and engine == "scalar":
                    continue
                metrics = one("throughput", **key)
                need(metrics["digest"] == digest, f"oracle digest mismatch {key}")
                if engine == "cuda":
                    need(metrics["hot"]["digest"] == metrics["detail"]["digest"] == digest
                         and metrics["hot"]["d2h_bytes"] == 16
                         and metrics["detail"]["d2h_bytes"] == 16 + batch * cycles * 112,
                         "bad CUDA checksum or transfer")
                    cache = one("cuda_cache", batch=batch, mutated=mutated)["pair"]
                    need([(r["cache_hit"], r["digest"], r["status"]) for r in cache]
                         == [(False, digest, "pass"), (True, digest, "pass")], "bad CUDA cache pair")
    need(not lanes, "unexpected lane records")
    print(f"PASS LaneArray-N16: {sizes}, {cycles} edges, seed={seed}, {engines}")


if __name__ == "__main__":
    verify(Path(sys.argv[1]))

"""Drive the reference only as far as demanded by observed retirements."""

from collections import Counter, defaultdict, deque
from contextlib import ExitStack
import json
from pathlib import Path

from . import SCHEMA, SAMPLING


class Difference(Exception):
    def __init__(self, code, **context):
        self.report = dict(ok=False, code=code, **context)


def expect(condition, code, **data):
    if not condition:
        raise Difference(code, **data)


def unsigned(value):
    return type(value) is int and value >= 0


def name(value):
    return isinstance(value, str) and bool(value.strip())


def shape(value, keys):
    expect(isinstance(value, dict) and value.keys() == set(keys.split()),
           "SHAPE", required=keys, observed=value)


def effect(pair):
    return isinstance(pair, list) and len(pair) == 2 and all(map(unsigned, pair))


def store(item):
    shape(item, "logical_store_id byte_addr mask data")
    expect(name(item["logical_store_id"]) and unsigned(item["mask"]) and item["mask"]
           and unsigned(item["byte_addr"]) and unsigned(item["data"]), "STORE", observed=item)
    return item["logical_store_id"]


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON key")
    return obj


def invalid(value):
    raise ValueError(f"invalid JSON constant {value}")


class Stream:
    def __init__(self, stream, side, limits, require_bus):
        self.stream, self.side = stream, side
        self.lines = self.cycle = self.idle = self.wait = 0
        self.limits, self.require_bus = limits, require_bus
        self.order = Counter()
        self.tokens, self.live, self.killed = set(), set(), set()
        self.pending, self.departed, self.stores = {}, set(), set()
        self.done = False

    def read(self):
        line = self.stream.readline()
        expect(line, "TRUNCATED", side=self.side)
        self.lines += 1
        try:
            value = json.loads(line, object_pairs_hook=unique, parse_constant=invalid)
            expect(isinstance(value, dict), "OBJECT", side=self.side)
            return value
        except (ValueError, RecursionError) as exc:
            raise Difference("JSON", side=self.side, error=str(exc)) from exc

    def header(self):
        h = self.read()
        shape(h, "schema sampling design image seed model config tool")
        expect(h["schema"] == SCHEMA and h["sampling"] == SAMPLING, "VERSION", observed=h)
        expect(unsigned(h["seed"]) and isinstance(h["config"], dict)
               and all(name(h[k]) for k in ("design", "image", "model", "tool")),
               "HEADER", observed=h)
        return h

    def debug(self, item):
        shape(item, "slot token stage parent reason transaction")
        token, stage = item["token"], item["stage"]
        expect(unsigned(item["slot"]) and name(token) and name(stage)
               and all(item[k] is None or name(item[k]) for k in ("parent", "reason", "transaction")),
               "DEBUG", observed=item)
        if stage == "accept":
            expect(token not in self.live and token not in self.killed and token not in self.tokens,
                   "REUSE", token=token)
            self.live.add(token)
        elif stage == "cancel":
            expect(token not in self.tokens and token not in self.killed, "CANCEL", token=token)
            self.live.discard(token)
            self.killed.add(token)

    def retirement(self, item):
        shape(item, "hart order token pc insn next_pc kind gpr csr trap store")
        hart, token = item["hart"], item["token"]
        expect(all(unsigned(item[k]) for k in ("hart", "order", "pc", "insn", "next_pc"))
               and name(token) and (item["gpr"] is None or effect(item["gpr"]))
               and isinstance(item["csr"], list) and all(map(effect, item["csr"])),
               "RETIRE", observed=item)
        if item["kind"] == "trap":
            expect(isinstance(item["trap"], dict) and item["trap"]
                   and item["gpr"] is None and item["store"] is None, "TRAP", observed=item)
        else:
            expect(item["kind"] == "retire" and item["trap"] is None, "KIND", observed=item)
        expect(item["order"] == self.order[hart], "ORDER", expected=self.order[hart], observed=item)
        expect(token not in self.killed, "CANCELLED", observed=item)
        expect(token not in self.tokens, "REUSE", observed=item)
        self.live.discard(token)
        self.tokens.add(token)
        self.order[hart] += 1
        if item["store"] is not None:
            key = hart, store(item["store"])
            expect(key not in self.stores, "DUP_STORE", observed=item)
            self.stores.add(key)
            self.pending[key] = item["store"]

    def departure(self, item):
        shape(item, "hart logical_store_id byte_addr mask data")
        payload = item.copy()
        hart = payload.pop("hart")
        expect(unsigned(hart), "BUS", observed=item)
        key = hart, store(payload)
        expect(key not in self.departed, "DUP_BUS", observed=item)
        expect(key in self.pending, "EARLY_BUS", observed=item)
        expect(self.pending[key] == payload, "BUS_DATA", expected=self.pending[key], observed=item)
        self.departed.add(key)
        del self.pending[key]

    def progress(self, row):
        if row["arch"]:
            self.idle = self.wait = 0
        elif row["wait"] is not None:
            self.wait += 1
            expect(self.wait <= self.limits["external"], "EXTERNAL_TIMEOUT")
        else:
            self.idle += 1
            phase = "idle" if self.tokens else "first"
            expect(self.idle <= self.limits[phase], phase.upper() + "_TIMEOUT")

    def finish(self, row):
        shape(row, "end drained")
        expect(unsigned(row["end"]) and row["end"] == self.cycle and row["drained"] is True,
               "INCOMPLETE", observed=row)
        expect(not self.live, "LIVE_TAIL", tokens=sorted(self.live))
        if self.require_bus or self.departed:
            expect(not self.pending, "BUS_TAIL", pending=[list(key) for key in self.pending])
        if self.stream.readline():
            self.lines += 1
            raise Difference("TRAILING", side=self.side)
        self.done = True

    def records(self):
        try:
            yield from self._records()
        except Difference as error:
            error.report["side"] = self.side
            raise

    def _records(self):
        while True:
            row = self.read()
            if "end" in row:
                self.finish(row)
                return
            # State is optional for adapters with only pre-edge ports.
            row.setdefault("state", {})
            shape(row, "cycle inputs state debug arch bus wait")
            expect(unsigned(row["cycle"]) and row["cycle"] == self.cycle
                   and isinstance(row["inputs"], dict) and isinstance(row["state"], dict)
                   and all(isinstance(row[k], list) for k in ("debug", "arch", "bus"))
                   and (row["wait"] is None or name(row["wait"])), "FRAME", observed=row)
            self.progress(row)
            for item in row["debug"]:
                self.debug(item)
            commits = [item["token"] for item in row["debug"] if item["stage"] == "commit"]
            for index, item in enumerate(row["arch"]):
                self.retirement(item)
                if commits:
                    expect(index < len(commits) and commits[index] == item["token"],
                           "LINK", debug=commits, observed=item)
                yield item
            expect(not commits or len(commits) == len(row["arch"]), "LINK", debug=commits)
            for item in row["bus"]:
                self.departure(item)
            self.cycle += 1


def semantic(item):
    fields = item.copy()
    del fields["token"]
    if fields["store"] is not None:
        fields["store"] = fields["store"].copy()
        del fields["store"]["logical_store_id"]
    return fields


def match(ref, actual):
    for stream in (ref, actual):
        try:
            stream.evidence = stream.header()
        except Difference as error:
            error.report["side"] = stream.side
            raise
    rh, ah = ref.evidence, actual.evidence
    for key in ("image", "seed", "config"):
        expect(json.dumps(rh[key], sort_keys=True) == json.dumps(ah[key], sort_keys=True),
               "INPUT", field=key, expected=rh[key], observed=ah[key])
    source = ref.records()
    backlog = defaultdict(deque)
    matched = 0
    for observed in actual.records():
        queue = backlog[observed["hart"]]
        while not queue:
            item = next(source, None)
            expect(item is not None, "EXTRA", observed=observed)
            backlog[item["hart"]].append(item)
        expected = queue.popleft()
        left, right = semantic(expected), semantic(observed)
        for key in left:
            same = left[key] == right[key]
            if key == "trap" and left[key] is not None:
                same = json.dumps(left[key], sort_keys=True) == json.dumps(right[key], sort_keys=True)
            expect(same, "DIFF", field=key,
                   expected=expected, observed=observed)
        matched += 1
    tail = next((q[0] for q in backlog.values() if q), None)
    if tail is None:
        tail = next(source, None)
    expect(tail is None, "MISSING", expected=tail)
    expect(matched, "EMPTY")
    return dict(ok=True, code="MATCH", matched=matched)


def save(directory, ref, actual, options, report):
    directory.mkdir(parents=True, exist_ok=False)
    for reader in (ref, actual):
        reader.stream.seek(0)
        with (directory / (reader.side + ".jsonl")).open("xb") as target:
            for _ in range(reader.lines):
                target.write(reader.stream.readline())
    (directory / "failure.json").write_text(
        json.dumps(dict(options=options, report=report), indent=2) + "\n", encoding="utf8")


def compare(reference_path, actual_path, *, prefix=None, first=1000, idle=1000,
            external=10000, require_bus=False):
    limits = dict(first=first, idle=idle, external=external)
    if not all(map(unsigned, limits.values())):
        raise ValueError("timeout budgets must be nonnegative integers")
    with ExitStack() as stack:
        def open_file(path):
            return stack.enter_context(Path(path).open("rb"))
        ref = Stream(open_file(reference_path), "reference", limits, False)
        dut = Stream(open_file(actual_path), "actual", limits, require_bus)
        try:
            report = match(ref, dut)
        except Difference as error:
            report = error.report
            for reader in (ref, dut):
                report[reader.side] = dict(lines=reader.lines, cycle=reader.cycle,
                                           drained=reader.done)
            if prefix is not None:
                save(Path(prefix), ref, dut, dict(limits, require_bus=require_bus), report)
        return report


def replay(directory):
    directory = Path(directory)
    saved = json.loads((directory / "failure.json").read_text(encoding="utf8"))
    observed = compare(directory / "reference.jsonl", directory / "actual.jsonl", **saved["options"])
    return dict(ok=not observed["ok"] and saved["report"] == observed, observed=observed)

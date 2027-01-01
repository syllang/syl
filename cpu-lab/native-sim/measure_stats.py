"""Paired single-trace analysis. Input order is the actual execution order."""
import random
import statistics

TARGETS = (1, 3, 5, 10)
INTERACTIONS = (("T02", "T03"), ("T02", "T04"), ("T06", "T07"))


def spread(samples):
    median = statistics.median(samples)
    return dict(median=median, min=min(samples), max=max(samples),
                relative_range=(max(samples) - min(samples)) / median)


def bootstrap(samples):
    rng = random.Random(20261231)
    medians = sorted(statistics.median(rng.choices(samples, k=len(samples)))
                     for _ in range(20000))
    return [medians[499], medians[19499]]


def paired(rows, a, b):
    if len(rows) < 7 or a == b:
        raise ValueError("need seven or more pairs and distinct contenders")
    for index, row in enumerate(rows):
        if list(row) != ([b, a] if index % 2 else [a, b]):
            raise ValueError("pair order or membership")
    left = [r[a]["hot_ns"] for r in rows]
    right = [r[b]["hot_ns"] for r in rows]
    ratios = [x / y for x, y in zip(left, right)]
    low, high = bootstrap(ratios)
    metrics = {k: spread(v) for k, v in [(a, left), (b, right), ("ratio", ratios)]}
    noisy = any(s["relative_range"] > .10 for s in metrics.values())
    crossing = [t for t in TARGETS if low <= t <= high]
    return dict(pairs=len(rows), baseline=a, candidate=b, hot_ns_and_ratio=metrics,
                ratios=ratios, ci95=[low, high], noisy=noisy, crossing=crossing,
                uncertain=noisy or bool(crossing),
                above=[t for t in TARGETS if low > t])


def subsets(names):
    names = frozenset(names)
    result = {frozenset(), names}
    for name in names:
        result.update((frozenset([name]), names - {name}))
    for pair in INTERACTIONS:
        if names.issuperset(pair):
            result.add(frozenset(pair))
    return sorted(result, key=lambda s: (len(s), sorted(s)))


def label(names):
    return "jit-" + ("+".join(sorted(names)) or "base")


def contrasts(names, chosen):
    """B/A, C/D in throughput, and interactions relative to multiplicative gain."""
    groups = {}
    for name in sorted(names):
        groups["only-" + name] = [label([]), label([name])]
        if name in chosen:
            groups["drop-" + name] = [label(chosen - {name}), label(chosen)]
    for x, y in INTERACTIONS:
        if {x, y}.issubset(names):
            groups[x + "*" + y] = [label([x]), label([y]), label([]), label([x, y])]
    return groups


def interaction(rows, group):
    # gain(x+y)/(gain(x)*gain(y)) = t(x)*t(y)/(t(base)*t(x+y))
    if len(rows) < 7:
        raise ValueError("too few blocks")
    values = []
    for index, row in enumerate(rows):
        if list(row) != (group[::-1] if index % 2 else group):
            raise ValueError("block order or membership")
        x, y, base, both = (row[k]["hot_ns"] for k in group)
        values.append(x * y / (base * both))
    return dict(interaction=spread(values), ratios=values, ci95=bootstrap(values),
                uncertain=spread(values)["relative_range"] > .10)

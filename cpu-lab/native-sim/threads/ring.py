"""One ring of registered words. Cut only the arcs leaving registers."""


def spans(tiles, threads):
    if threads not in (1, 2, 4, 8) or tiles < threads:
        raise ValueError("each worker must own at least one register")
    return [range(i * tiles // threads, (i + 1) * tiles // threads)
            for i in range(threads)]


def source(tiles, depth, span):
    ports = ["clk:in Clock<D>", "rst:in Reset<D>", "word:in UInt<64>"]
    cut = len(span) != tiles
    if cut:
        ports.append("rx:in UInt<64>")
    ports.extend(f"tx{i}:out UInt<64>" for i in span)
    lines = ["cell Ring<D:Domain>(" + ", ".join(ports) + ") {"]
    lines.extend(f"    reg q{i}:UInt<64> reset(rst,0)" for i in span)
    # The only replicated RTL is this pure fanout cone (two ops per stage).
    prev = "word"
    for k in range(depth):
        lines.append(f"    signal fan{k}:UInt<64> := ({prev} * {5+2*k}) xor word")
        prev = f"fan{k}"
    for i in span:
        left = "rx" if cut and i == span.start else f"q{(i-1) % tiles}"
        lines.append(f"    signal base{i}:UInt<64> := ({left} + {i+1}) xor q{i}")
        v = f"base{i}"
        for k in range(depth):
            stage = f"stage{i}x{k}"
            lines.append(f"    signal {stage}:UInt<64> := ({v} * {3+2*k}) xor {prev}")
            v = stage
        lines += [f"    next q{i} := {v}", f"    tx{i} := {v}"]
    return "\n".join(lines + ["}", ""])


def compare(reference, parts, cycles, tiles):
    """Compare all pre-edge D inputs, including reset cycles, in cycle order."""
    layout = spans(tiles, len(parts))
    with reference.open("rb") as ref:
        streams = []
        try:
            for path in parts:
                streams.append(path.open("rb"))
            for cycle in range(cycles):
                expected = ref.read(tiles * 8)
                if len(expected) != tiles * 8:
                    raise ValueError(f"short reference at cycle {cycle}")
                for f, span in zip(streams, layout):
                    data = f.read(len(span) * 8)
                    if data != expected[span.start * 8:span.stop * 8]:
                        for j, tile in enumerate(span):
                            got = data[j*8:j*8+8]
                            want = expected[tile*8:tile*8+8]
                            if got != want:
                                raise ValueError(f"cycle {cycle} tile {tile} "
                                                 f"expected {want.hex()} got {got.hex()}")
            if any(f.read(1) for f in [ref, *streams]):
                raise ValueError("extra trace bytes")
        finally:
            for f in streams:
                f.close()

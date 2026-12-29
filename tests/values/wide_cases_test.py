"""Constant word boundaries paired with 64-bit controls and explicit rejections."""

from reference_test import Probe, Word, choose, decl, equality, identity

WIDTHS = (1, 8, 63, 64, 65, 127, 128, 256)
RANGE = "E_MIDDLE_LITERAL_OUT_OF_RANGE"
LIMIT = "E_MIDDLE_CONST_WORD_LIMIT"


def boundary(ty):
    """Compare bare arithmetic with operations on explicitly typed operands."""
    w = ty.width
    high = f"1 << {w - 1}"
    minimum = f"-({high})"
    negative = -1 if w == 1 else -2
    literal = str(negative) if ty.signed else high
    value = negative if ty.signed else 1 << (w - 1)
    for scope in ("top", "local"):
        prefix = f"{ty}.{scope}"
        for route in ("direct", "id", "alias", "extend"):
            p = Probe(scope)
            p.origin.append(decl("X", ty, literal))
            key = f"{prefix}.{route}"
            if route == "direct":
                yield p.finish(key, "wide_direct", ty, ty.bits(value))
                continue
            p.top.insert(0, identity(ty))
            arg = "X"
            if route == "alias":
                p.origin.append(decl("Alias", None, "(X)"))
                arg = "Alias"
            p.origin.append(decl("Y", ty if route == "id" else None, f"hold({arg})"))
            if route == "extend":
                wide = Word(w + 1, ty.signed)
                yield p.finish(key, "wide_extend", wide, wide.bits(value), f"q := resize<{w + 1}>(Y)")
            else:
                yield p.finish(key, "wide_identity", ty, ty.bits(value), "q := Y")

        # Keep the sign bit and every lower bit distinguishable. A comparison
        # that only looks at the low 64 bits would accept both values as zero.
        p = Probe(scope, [equality(ty)])
        p.origin.extend([decl("X", ty, minimum if ty.signed else high),
                         decl("Zero", ty, 0), decl("E", "bool", "same(X, Zero)")])
        yield p.finish(prefix + ".distinct", "wide_compare", "Bit", "0", choose("E"))

        for name, expr in (("overflow", high if ty.signed else f"1 << {w}"),
                           ("underflow", f"{minimum} - 1" if ty.signed else "-1")):
            p = Probe(scope)
            if scope == "local":
                p.top.append(identity(ty))
                expr = f"hold({expr})"
            p.origin.append(decl("X", ty, expr))
            yield p.finish(f"{prefix}.{name}", "wide_rejection", ty, None, code=RANGE)

    if ty.signed:
        p = Probe("top", [identity(ty)])
        p.origin.append(decl("X", ty, f"hold({minimum})"))
        yield p.finish(f"{ty}.bare_min", "wide_argument", ty, ty.bits(ty.minimum))
    else:
        p = Probe("top", [identity(ty)])
        p.origin.append(decl("X", ty, f"hold((1 << {w}) - 1)"))
        yield p.finish(f"{ty}.bare_max", "wide_argument", ty, ty.bits(ty.maximum))


def arithmetic(ty):
    w = ty.width
    if w == 1:
        # Neither signed +1 nor a divisor of 2 fits this format.
        p = Probe("top", [identity(ty)])
        val = -1 if ty.signed else 1
        p.origin.extend([decl("A", ty, val), decl("X", ty, "hold(A + A)")])
        yield p.finish(f"{ty}.wrap", "wide_wrap", ty, ty.bits(ty.wrap(val + val)))
        return

    # Begin at the sign bit and subtract one to obtain the signed maximum.
    # For unsigned words, subtracting one from zero sets every bit.
    start = ty.minimum if ty.signed else 0
    maximum = ty.wrap(start - 1)
    wrapped = ty.wrap(maximum + 1)
    operands = [decl("One", ty, 1), decl("Start", ty, f"One << {w - 1}" if ty.signed else 0),
                decl("Max", ty, "Start - One")]

    for scope in ("top", "local"):
        prefix = f"{ty}.{scope}"
        for label, expr, value in (
            ("wrap", "Max + One", wrapped),
            ("mixed", "(Max + 1) / 2", wrapped // 2),
            ("match", "match 1 { 0 => 7, _ => Max + One, }", wrapped),
            ("select", "select priority { Flag => Start - One, default => 7, }", maximum),
        ):
            p = Probe(scope, [identity(ty)])
            p.origin.extend(operands)
            if label == "select":
                p.origin.append(decl("Flag", "bool", "true") if scope == "top"
                                else decl("Flag", "Bit", 1))
            p.origin.extend([decl("X", None, expr), decl("Y", ty, "hold(X)")])
            yield p.finish(f"{prefix}.{label}", "wide_" + label, ty, ty.bits(value), "q := Y")

    # A sparse pattern distinguishes each limb and exercises bit operations
    # without spelling an out-of-range token in a source literal.
    pattern = ty.wrap((1 << (w - 1)) | (1 << (w // 2)) | 1)
    p = Probe("cross", [identity(ty)])
    p.origin.extend([decl("One", ty, 1), decl("High", ty, f"One << {w - 1}"),
                     decl("X", ty, f"High or (One << {w // 2}) or One")])
    p.sink.extend([decl("One", ty, 3), decl("Alias", None, "(X)"),
                   decl("Y", ty, "hold(Alias)")])
    yield p.finish(f"{ty}.shadow", "wide_shadow", ty, ty.bits(pattern), "q := Y")


def operations(ty):
    w = ty.width
    if w == 1:
        return
    # Keep the high bit set. A nonzero remainder distinguishes truncation
    # toward zero from Python's floor division for negative operands.
    expr = f"-(1 << {w - 1}) + 3" if ty.signed else f"(1 << {w}) - 4"
    a = ty.minimum + 3 if ty.signed else ty.maximum - 3
    divisor = 7
    quotient = abs(a) // divisor
    if a < 0:
        quotient = -quotient
    sign_extended = Word(w, signed=True).wrap(a)
    for name, operation, value in (
        ("multiply", "A * B", a * divisor),
        ("divide", "A / B", quotient),
        ("remainder", "A % B", a - quotient * divisor),
        ("right", "A >> 3", a >> 3),
        ("forced", "A >>> 3", sign_extended >> 3),
        ("overshift", f"A >> {w}", a >> w),
        ("left", f"A << {w - 2}", a << (w - 2)),
    ):
        for scope in (("top", "local") if name == "right" else ("top",)):
            p = Probe(scope, [identity(ty)])
            p.origin.extend([decl("A", ty, expr), decl("B", ty, divisor),
                             decl("X", ty, f"hold({operation})")])
            yield p.finish(f"{ty}.{scope}.{name}", "wide_ops", ty, ty.bits(ty.wrap(value)))


def divisor_cases():
    """A zero divisor is invalid when evaluating a selected function argument."""
    for width in (8, 65, 256):
        for signed in (True, False):
            ty = Word(width, signed)
            a = -7 if signed else 7
            for label, op in (("div", "/"), ("rem", "%")):
                expr = f"A {op} Zero"
                for mode in ("direct", "alias", "inactive"):
                    p = Probe("top" if mode == "direct" else "local", [identity(ty)])
                    p.origin.extend([decl("A", ty, a), decl("Zero", ty, 0)])
                    arg = expr
                    if mode == "alias":
                        p.origin.append(decl("Tmp", ty, expr))
                        arg = "Tmp"
                    if mode == "inactive":
                        arg = f"match 1 {{ 0 => {expr}, _ => A, }}"
                    p.origin.append(decl("X", ty, f"hold({arg})"))
                    key = f"{ty}.{label}.{mode}"
                    if mode == "inactive":
                        yield p.finish(key, "wide_inactive", ty, ty.bits(a))
                    else:
                        yield p.finish(key, "wide_zero", ty, None,
                                       code="E_MIDDLE_INVALID_CONST_BINARY")


def limits():
    p = Probe("top")
    p.origin.append(decl("X", Word(256), 1 << 128))
    yield p.finish("token.limit", "wide_rejection", Word(256), None, code="E_SYNTAX_INTEGER_LITERAL")

    # The value limit and the work limit must both fail before allocation or
    # truncation can turn the operation into a plausible small answer.
    for name, width, expr in [
        ("value", 1_048_577, "1"),
        ("work", 131_136, "High * High"),
    ]:
        ty = Word(width)
        p = Probe("top", [identity(ty)])
        if name == "work":
            p.origin.append(decl("One", ty, 1))
            p.origin.append(decl("High", ty, f"One << {width - 1}"))
        p.origin.append(decl("X", ty, f"hold({expr})"))
        yield p.finish(f"limit.{name}", "resource_limit", ty, None, code=LIMIT)


def wide_cases():
    rows = []
    for width in WIDTHS:
        for signed in (True, False):
            ty = Word(width, signed)
            rows.extend(boundary(ty))
            rows.extend(arithmetic(ty))
            rows.extend(operations(ty))
    rows.extend(divisor_cases())
    rows.extend(limits())
    if len({row.id for row in rows}) != len(rows):
        raise ValueError("Duplicate wide program")
    return rows

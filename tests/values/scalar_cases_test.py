"""Reconstruct the 1,732 checked scalar programs and their original expectations."""

from __future__ import annotations

import hashlib
from typing import NamedTuple

from reference_test import Case, Probe, Word, choose, decl, equality, identity

# The canonical JSONL includes the complete source, name, bit pattern and error
# category for each program, including cases sharing the same expression.
CORPUS_SHA256 = "8b97342b897b9bd8486812fd5216d03ad41f837fda56888ca81257fe44be837c"
N, S, U = "nat", Word(8, signed=True), Word(8)
TYPE = "E_MIDDLE_TYPE_MISMATCH"
RANGE = "E_MIDDLE_LITERAL_OUT_OF_RANGE"
GUARD = "E_MIDDLE_SELECT_GUARD_REQUIRES_BIT"
SCOPES = ("top", "local")
BRANCHES = ("select_first", "select_default", "match", "match_default")


class Seed(NamedTuple):
    name: str
    ty: str | Word
    expr: str
    operands: tuple[int, ...]
    value: int

    def start(self, scope):
        p = Probe(scope)
        for name, value in zip("ABC", self.operands):
            if name in self.expr:
                p.origin.append(decl(name, self.ty, value))
        return p

    @property
    def bits(self):
        return (U if self.ty == N else self.ty).bits(self.value)


# Bare arithmetic is checked at the destination. A natural subtraction
# saturates, and each typed word operation wraps before the next operation.
SEEDS = (
    Seed("nat_sub", N, "1 - 3", (), max(1 - 3, 0)),
    Seed("nat_add", N, "127 + 1", (), 127 + 1),
    Seed("nat_div", N, "(255 + 1) / 2", (), (255 + 1) // 2),
    Seed("signed_sub", S, "1 - 3", (), 1 - 3),
    Seed("signed_neg", S, "-2", (), -2),
    Seed("uint_add", U, "127 + 1", (), 127 + 1),
    Seed("uint_div", U, "(255 + 1) / 2", (), (255 + 1) // 2),
    Seed("uint_diff", U, "(1 - 3) + 4", (), (1 - 3) + 4),
    Seed("n_sub", N, "A - B", (1, 3), max(1 - 3, 0)),
    Seed("n_add", N, "A + B", (127, 1), 127 + 1),
    Seed("n_div", N, "(A + B) / C", (255, 1, 2), (255 + 1) // 2),
    Seed("s_sub", S, "A - B", (1, 3), S.wrap(1 - 3)),
    Seed("s_add", S, "A + B", (127, 1), S.wrap(127 + 1)),
    Seed("u_sub", U, "A - B", (1, 3), U.wrap(1 - 3)),
    Seed("u_add", U, "A + B", (127, 1), U.wrap(127 + 1)),
    Seed("u_div", U, "(A + B) / C", (255, 1, 2), U.wrap(255 + 1) // 2),
)


def declarations(scopes):
    for row in SEEDS:
        for scope in scopes:
            for annotation in (row.ty, None):
                if not annotation and not row.operands and row.ty != N:
                    # Removing the only width would make the expression natural.
                    continue
                mode = "explicit" if annotation else "inferred"
                yield row, scope, annotation, f"{row.name}.{scope}.{mode}"


def observe(p, row, key, group, route):
    ty = row.ty
    if route.startswith("same"):
        p.top.insert(0, equality(ty))
        name = "Expected" if route == "same" else "Ref"
        value = 0 if route == "same_zero" else row.value
        ref = decl(name, None, "(X)") if route == "same_self" else decl(name, ty, value)
        p.sink.extend([ref, decl("Test", "bool", f"same(X, {name})")])
        return p.finish(key, group, "Bit", str(int(value == row.value)), choose("Test"))
    if route in ("direct_eq", "raw_eq"):
        value = 0 if route == "direct_eq" else row.value
        p.sink.append(decl("Ref", ty, value))
        drive = "q := X eq Ref"
        if p.scope == "top" or ty == N:
            p.sink.append(decl("Test", "bool", "X == Ref"))
            drive = choose("Test")
        return p.finish(key, group, "Bit", str(int(value == row.value)), drive)
    arg = "X"
    if route.startswith("alias"):
        p.sink.append(decl("Alias", None, "(X)"))
        arg = "Alias"
    if "id" in route:
        p.top.insert(0, identity(ty))
        p.sink.append(decl("Y", ty if route.endswith("typed") else None, f"hold({arg})"))
        arg = "Y"
    return p.finish(key, group, ty, row.bits, f"q := {arg}")


def branch(p, expr, label, fallback="7", *, bit_guard=True):
    first = label == "select_first"
    guard = "true" if first else "false"
    if bit_guard and p.scope == "local" and label.startswith("select"):
        p.origin.append(decl("Flag", "Bit", int(first)))
        guard = "Flag"
    return {
        "select_first": f"select priority {{ {guard} => {expr}, default => {fallback}, }}",
        "select_default": f"select priority {{ {guard} => {fallback}, default => {expr}, }}",
        "match": f"match true {{ true => {expr}, false => {fallback}, }}",
        "match_default": f"match 1 {{ 0 => {fallback}, _ => {expr}, }}",
    }[label]


def basic_cases():
    routes = ("direct", "alias", "id", "alias_id", "alias_id_typed", "same_zero",
              "same_self", "same_expected", "direct_eq", "raw_eq")
    for row, scope, annotation, prefix in declarations((*SCOPES, "cross")):
        x = decl("X", annotation, row.expr)
        for route in routes:
            if scope == "cross" and route in ("direct", "id"):
                continue
            p = row.start(scope)
            p.origin.append(x)
            yield observe(p, row, f"{prefix}.{route}", "values", route)
        if scope == "cross":
            continue
        if row.ty == N and scope == "local":
            for flag, a, b in [("true", "X", 7), ("false", 7, "X")]:
                p = row.start(scope)
                p.origin.append(x)
                drive = f"if {flag} {{ q := {a} }} else {{ q := {b} }}"
                yield p.finish(f"{prefix}.if_{flag}", "branches", N, row.bits, drive)
        else:
            for label in BRANCHES:
                p = row.start(scope)
                other = "7"
                if row.ty != N:
                    p.origin.append(decl("Fallback", row.ty, 7))
                    other = "Fallback"
                p.origin.append(decl("X", annotation, branch(p, row.expr, label, other)))
                yield p.finish(f"{prefix}.{label}.direct", "branches", row.ty, row.bits)
        if row.operands and row.ty != N:
            p = row.start(scope)
            p.origin.extend([x, decl("Alias", None, "(X)")])
            wide = Word(16, row.ty.signed)
            yield p.finish(prefix + ".extend", "widen", wide, wide.bits(row.value),
                           "q := resize<16>(Alias)")


def boundaries():
    for scope in SCOPES:
        for key, ty, expr, code in (
            ("neg_nat", N, "-2", TYPE), ("max_nat", N, "18446744073709551615 + 1", TYPE),
            ("divide_zero", N, "(255 + 1) / 0", "E_MIDDLE_INVALID_CONST_BINARY"),
            ("unsigned_negative", U, "1 - 3", RANGE), ("unsigned_neg_literal", U, "-2", RANGE),
            ("uint_high", U, "255 + 1", RANGE), ("signed_low", S, "-129", RANGE),
            ("signed_high", S, "127 + 1", RANGE), ("signed_div", S, "(255 + 1) / 2", RANGE),
            ("bad_natural_arg", N, "hold(true)", TYPE), ("bad_nat_sub_arg", N, "hold(-2)", TYPE),
        ):
            p = Probe(scope, [identity(ty)] if "hold" in expr else [])
            p.origin.append(decl("X", ty, expr))
            yield p.finish(f"invalid.{scope}.{key}", "rejection", ty, None, code=code)
        for key, ty, expr, result in (
            ("nat_sub_invalid_dest", U, "N - 2", None), ("nat_overflow_alias", U, "N + 256", None),
            ("nat_bad_signed", S, "N + 128", None),
            ("natural_to_signed", S, "N - 2", -2), ("natural_to_uint", U, "N + 4", 4),
        ):
            p = Probe(scope)
            p.origin.extend([decl("N", N, "1 - 3"), decl("Y", ty, expr), decl("Alias", None, "Y")])
            if result is None:
                yield p.finish(f"invalid.{scope}.{key}", "rejection", ty, None, "q := Alias", RANGE)
            else:
                yield p.finish(f"cast.{scope}.{key}", "conversion", ty, ty.bits(result), "q := Alias")
    yield Probe("local").finish("drive.hardware_signed", "drive", S, S.bits(-2), "q := 1 - 3")
    yield Probe("local").finish("drive.hardware_uint", "drive", U, U.bits(128), "q := (255 + 1) / 2")


def mixed_cases():
    division = (255, 1, 2)
    wrapped = U.wrap(255 + 1) // 2
    for row in (
        Seed("full", U, "(A + B) / C", division, wrapped),
        Seed("literal_divisor", U, "(A + B) / 2", division, wrapped),
        Seed("literal_rhs", U, "(A + 1) / C", division, wrapped),
        Seed("literal_lhs", U, "(255 + B) / C", division, wrapped),
        Seed("literal_rhs_div", U, "(A + 1) / 2", division, wrapped),
        Seed("literal_lhs_div", U, "(255 + B) / 2", division, wrapped),
        Seed("signed_add_rhs", S, "A + 1", (127, 1), S.wrap(127 + 1)),
        Seed("signed_add_lhs", S, "127 + B", (127, 1), S.wrap(127 + 1)),
        Seed("signed_sub_rhs", S, "A - 3", (1, 3), S.wrap(1 - 3)),
        Seed("signed_sub_lhs", S, "1 - B", (1, 3), S.wrap(1 - 3)),
        Seed("unsigned_sub_rhs", U, "A - 3", (1, 3), U.wrap(1 - 3)),
        Seed("unsigned_sub_lhs", U, "1 - B", (1, 3), U.wrap(1 - 3)),
    ):
        for scope in SCOPES:
            for mode, annotation in [("typed", row.ty), ("inferred", None)]:
                prefix = f"{row.name}.{scope}.{mode}"
                if row.name == "full":
                    # An unsized alternative must not widen a selected sum.
                    names = ("branch_true", "branch_other", "match", "match_other")
                    for name, label in zip(names, BRANCHES):
                        p = row.start(scope)
                        p.origin.append(decl("X", annotation, branch(p, row.expr, label)))
                        yield p.finish(f"{prefix}.{name}", "unselected_literal", row.ty, row.bits)
                else:
                    for route in ("direct", "id", "alias_id", "same"):
                        p = row.start(scope)
                        p.origin.append(decl("X", annotation, row.expr))
                        yield observe(p, row, f"{prefix}.{route}", "mixed_literals", route)


def arguments():
    for scope in SCOPES:
        for row in SEEDS:
            p = row.start(scope)
            p.top.insert(0, identity(row.ty))
            p.origin.append(decl("Y", row.ty, f"hold({row.expr})"))
            yield p.finish(f"{row.name}.{scope}.id", "direct_argument", row.ty, row.bits, "q := Y")

            p = row.start(scope)
            p.top.insert(0, equality(row.ty))
            p.origin.extend([decl("Ref", row.ty, row.value),
                             decl("E", "bool", f"same({row.expr}, Ref)")])
            yield p.finish(f"{row.name}.{scope}.same", "direct_argument", "Bit", "1", choose("E"))
        for name, ty, expr in (
            ("negative_natural", N, "-2"), ("signed_high", S, "127 + 1"),
            ("signed_div", S, "(255 + 1) / 2"), ("unsigned_low", U, "1 - 3"),
            ("unsigned_negative", U, "-2"),
        ):
            p = Probe(scope, [identity(ty)])
            p.origin.append(decl("Y", ty, f"hold({expr})"))
            yield p.finish(f"{name}.{scope}.id", "direct_invalid", ty, None, "q := Y",
                           TYPE if ty == N else RANGE)


def shadowing():
    for row in SEEDS:
        if not row.operands:
            continue
        for route in ("alias", "alias_id", "same_self"):
            p = row.start("cross")
            p.origin.append(decl("X", row.ty, row.expr))
            p.sink.append(decl("A", row.ty, 9))
            key = f"{row.name}.shadow.{route}"
            if route == "same_self":
                p.top.insert(0, equality(row.ty))
                p.sink.extend([decl("Alias", None, "(X)"), decl("E", "bool", "same(X, Alias)")])
                yield p.finish(key, "shadow", "Bit", "1", choose("E"))
            else:
                yield observe(p, row, key, "shadow", route)


def selections():
    # For each invalid local bool guard, test the same program with a Bit.
    for bit_guard in (False, True):
        for row, scope, annotation, prefix in declarations(SCOPES):
            for label in BRANCHES:
                local_select = scope == "local" and label.startswith("select")
                if bit_guard and not local_select:
                    continue
                for route in ("direct", "id"):
                    p = row.start(scope)
                    selected = branch(p, row.expr, label, bit_guard=bit_guard)
                    p.origin.append(decl("X", annotation, selected))
                    key = f"{prefix}.{label}.{route}"
                    group = "branches"
                    if local_select:
                        key += ".bit" if bit_guard else ".invalid_bool"
                        group = "local_bit_guard" if bit_guard else "invalid_local_bool"
                    case = observe(p, row, key, group, route)
                    if local_select and not bit_guard:
                        yield Case(key, group, case.source, None, GUARD)
                    else:
                        yield case


def scalar_cases():
    seen = {}
    for generate in (basic_cases, boundaries, mixed_cases, arguments, shadowing, selections):
        for case in generate():
            # Some routes coincide, e.g. comparing with zero and with the
            # expected value when that value is zero. Keep the first name.
            prior = seen.setdefault(case.id, case)
            if (prior.source, prior.expected, prior.code) != (case.source, case.expected, case.code):
                raise ValueError(f"Conflicting cases {prior.key} and {case.key}")
    rows = list(seen.values())
    digest = hashlib.sha256("".join(row.json_line() for row in rows).encode()).hexdigest()
    if len(rows) != 1732 or digest != CORPUS_SHA256:
        raise ValueError(f"Scalar inventory changed ({len(rows)} programs, sha256 {digest})")
    return rows

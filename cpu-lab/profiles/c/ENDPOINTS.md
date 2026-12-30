# Native assembly endpoints

Build from the repository root with `cargo build --locked --offline -p sylc`
after caching the locked dependencies. Set `SYLC` to that executable. A
standalone example is in [tests/cbind](../../tests/cbind/root_test.syl).

```sh
SYLC="${CARGO_TARGET_DIR:-target}/debug/sylc"
export SYLC
"$SYLC" inspect --package-root cpu-lab/tests/cbind \
  cpu-lab/tests/cbind/root_test.syl --top Pair
python3 -IB cpu-lab/tests/cbind/assembly_test.py
cargo test --locked --offline -p syl_elab --test assembly_test
cargo test --locked --offline -p syl_sema --test static_assembly_test
```

## Declaring a service

Place `@assembly` on a named cell with a body. Keys are identifiers scoped
to that cell. An ordinary `place` installs the cell. Its assembly stays a
separate instance boundary, so `inplace` on this cell is rejected. Changing
a top-level parameter can specialize the logic inside the participating
cells. Select a different assembly declaration to change the service graph.

| Declaration | Meaning |
| --- | --- |
| `@offer(k, source)` | Advertise one connection at rank 0 |
| `@offer(k, source, 2, 1)` | Advertise two connections at rank 1 |
| `@offer(k, source, pair)` | Read a named Syl constant of record type |
| `@request(k, sink)` | Request exactly one driver |
| `@depends(k, other)` | Require a declared predecessor in the acyclic service graph |

A named policy has exactly two natural fields, `capacity` and `rank`.
Use one non-generic record type for all policy records on a key. The
constant may be imported. Const MIR evaluates it before allocation. Both
fields fit in 32 bits and capacity must be positive. Do not use runtime
signals, unresolved generics or arbitrary expressions as policy arguments.

A source can be a cell input or local signal. A sink can be a cell output
or local signal. A direct named placement such as
`let left = place Reader<8>(data: read_left, value: out_left)`
also exports its connected output `left.value` as a potential source and
its input `left.data` as a potential sink. Connect these ports to whole
local signals. Named and positional actuals use the ordinary formal binder.
The declared port direction and the type of the actual signal both matter.
Loop-local names, conditional installations, partial projections and
interface views are outside this boundary.

Every request on a key must accept the same exact type and clock domain.
The provider must cover all requests on that key. The smallest eligible
rank wins. A tie at that rank is an error. The compiler never supplies a
runtime arbiter. Capacity is a static connection limit, so protocols with
mutual exclusion or backpressure still need their own hardware. An unused
offer is allowed. Each chosen edge becomes a normal signal drive before
EIR, subject to the usual driver, cycle and domain checks.

## Inspecting decisions

`sylc inspect --json` exposes the selected source, sink, rank as
`priority`, capacity, rejected candidates and both attribute locations in
`hierarchy[].assembly[]`. Use the instance path, canonical declaration
and specialized parameters together to identify the installation. A
request's position is the origin of the inferred drive. Changing the
source invalidates locations. Inspect the rebuilt design for fresh ones.

The example uses the same generic reader twice. Its lower-ranked provider
has only one connection, so the pair selects the shared provider. The
replay test checks 20 declaration permutations, six invalid changes,
native simulation, emitted SV stability, and an imported policy change
that selects the backup before restoring the original result.

The default evaluator allows one million steps, 65,536 records across
passes, and 4,096 direct installation references per assembly root.
The product of candidate and request counts for one service is also
limited to 65,536 to bound explanation size. Ordinary nested Syl
generators remain subject to the normal elaboration rules.

## Checking masked predicates against their consumers

`@partition(group, input, reserved, n)` reads the actual unary predicate
calls driving signals and outputs in this cell. The input must flow
directly into those calls. A nested expression or an additional use that
the checker cannot account for is an error. Both branches of a static
conditional count, even if one installation is disabled. The declared
number `n` counts predicate sites before specialization.

Alternatively `@partition(group, selector, reserved, n)` reads the guards
of a single-input selector map. Each non-default guard must call a unary
predicate on the map parameter. The results must be distinct integer
literals. A predicate compares a fixed-width unsigned input against a
masked value, for example `(w and 0xf0) eq 0x10`. An `or` of these comparisons
is also accepted. Word widths range from 1 to 128 bits.

The reserved predicate is a normal map. Two groups within a root using
the same reserved map share a namespace. Different inputs may reuse the
same predicate declaration. Distinct predicates in that namespace must
be disjoint, even across inputs with different masks. The diagnostic
includes a matching word and the two definition and call locations.
A separate reserved map creates an independent namespace. For an extra
predicate outside the selector, `@disjoint(group, predicate)` adds that
map to the group. For explicit groups with no selector,
`@partition(group, n)` checks the number of `@disjoint` declarations.

This checks the predicates and tag uniqueness. The protocol between
a tag value and the operation the host performs still needs an execution
test. Swapping two valid tags preserves uniqueness. Independent roots do
not share a namespace, and explicit additional predicates must be declared
on the root that needs the check. There is a budget of one million pair
comparisons per root.

With all host packages present, run the installed-project regressions
from the repository root using `python3 -IB cpu-lab/tests/cbind/partition_test.py`.
These include an imported definition change, a duplicate call on a
different output, overlapping patterns across lanes, invalid selector
tags, and positive controls for genuine sharing and disjoint patterns.

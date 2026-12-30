# V2 downstream privilege and translation policies

The installation unit is one ordinary Syl cell named Policy in
`extensions/policy.syl`. It can instantiate local cells and import other
packages. The fixed wrapper combines it with PolicySystem, the same RV64
implementation used by SystemCore. Existing SystemCore builds keep their
original ports and parameters and have no dependency on a policy file.

## Install, build, remove

Start in the editable CPU lab project created by the SDK. The cores and
packages directories may be read-only links. Use the SDK's sylc on PATH
or set SYLC to its absolute path. The commands use fresh output directories.

```sh
cp -n tests/privileged/example/test_policy.syl extensions/policy.syl
python3 -B cores/privileged/install_policy.py --lab . --out build/user
iverilog -g2012 -DPOLICY -s test_system -o build/user/run \
    build/user/core.sv tests/privileged/test_system.sv
python3 -B cores/privileged/install_policy.py --lab . --out build/base --disabled
python3 -B tests/privileged/test_install.py
```

Use --cache for physical I/D caching and --fp for F/D. --disabled builds
SystemCore with both custom policies off, even if the downstream file is
absent. Re-enable by using the normal build in another fresh directory.
The build saves core.sv, sources.json with source URIs and spans, and
install.json with top, parameters and SHA-256 digests. Edit only your
downstream source. The wrapper is copied from installed.syl.in for each
build. An invalid port or combinational feedback path stops compilation.
The executable never loads external plugin code.

The installation test creates a separate scratch project with the shipped
example, runs real RV64 code against both cache settings, deletes that
project's extension and checks the illegal instruction fallback. It leaves
your own extensions/policy.syl untouched. To run your own firmware, compile
a flat image linked at 0x80000000 and write its bytes to
build/user/test_image.hex as space-separated hex, padded to 65536 bytes.
Run `(cd build/user && vvp run)`. The testbench injects waits and retries.
End by writing word 0x5555 at physical address 0x100000. Example assembly
is tests/privileged/test_doorbell.S with -DPOLICY. For other peripherals
supply a bench with the physical port described in README.md.

## CSR service

Copy the port list in the example. Signals are synchronous, sampled before
each rising edge. State belongs to the downstream cell. Reset all local
state through rst. Mode codes are U=0, S=1, M=3.

* request means the oldest instruction is a custom CSR operation. The host
  owns the custom windows 0x800–0x8ff (U), 0x5c0–0x5ff (S) and
  0x7c0–0x7ff (M). Outside these windows the policy cannot override
  architectural behavior. InstalledCore leaves the built-in doorbell off.
* Decode csr in exactly one place. Return allow only for implemented
  operations and permitted access. The host also enforces the minimum
  privilege encoded by the address. Rejection traps with cause 2 and
  suppresses writes. mode, status, satp, pc and insn provide context.
* reading and writing are architectural intent flags, including CSRRW
  rd=x0 and CSRRS/CSRRC zero-source suppression. source is the GPR value
  or zero-extended immediate. Return the old CSR contents on data. The
  host computes value for write, set and clear. Never feed value or
  commit back into data or allow.
* Use commit and writing for state updates. For read side effects use
  commit and reading. request alone confers no authority. The host gates
  effect and flush with commit. Assert effect to publish an event and
  flush to invalidate all TLB entries before the next fetch. These are
  one-edge notifications. A device requiring backpressure needs a separate
  buffering protocol. Keep state updates local until commit.

## Memory service

* valid is a level throughout a memory operation. op codes are fetch 0,
  load 1, store 2, AMO read 5 and SC check 6. AMOs can have more than one
  MMU operation. va is the virtual byte address. effective includes MPRV.
  page_fault rejects before translation. Derive it only from request-side
  information and registered policy state, stable until completion.
* deny adds a physical access fault to PMP. It may use pa and ptw. Page
  table reads use supervisor access regardless of the originating mode.
  Address checks apply at probe, and pa may still hold a previous address
  before translation. Neither policy signal can override an existing fault
  or grant access forbidden by the base MMU. tlb_hit is an observation
  during lookup. done marks completion and failed marks failure. These
  observations must not drive combinational admission. If counting complete
  MMU operations, qualify with valid and done. For one event per CSR use
  commit, independently of memory stalls.
* InstalledCore exports all SystemCore ports plus accepted (custom CSR
  committed), event_valid, event_data (computed CSR value), flushed
  (invalidation scheduled) and policy_fault (a failed operation with an
  asserted policy veto). Inspect the ordinary trap, reason, badaddr and
  target for architectural results. The testbench prints policy rows as
  PC, instruction, accepted, event_valid, qualified data, flushed and
  policy_fault. Each event row carries PC, mode, status, instruction, rd,
  qualified result, trap, IRQ, reason, bad address and destination.

The sample combines a one-use S grant, a read-only ticket on passive reads,
an invalidation command, a virtual page restriction and a physical address
restriction. Its physical restriction is an exact start-address comparison,
not a general byte-range protection mechanism. Use PMP for range protection.

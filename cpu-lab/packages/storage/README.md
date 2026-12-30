# Storage ports

All arrays pack lane 0 at the least significant end. Inputs are known and
stable at the rising edge. Reset is synchronous active high. A synchronous
read samples the request at edge t and supplies its result during the
following cycle. A combinational read observes the current state before
the edge. BYPASS chooses a view including the current accepted write bytes
or bits in either case. Changing this option, the number of ports, the
physical mapping or SYNC_READ requires elaborating and checking the client
again. There is no hidden hazard interlock.

* `packages.storage.rf.RegisterFile<N,W,R,K,SYNC_READ,BYPASS>` has R reads
  and K independent writes, N >= 2, positive widths and port counts. All
  addresses have ceil(log2(N)) bits. Reset clears storage and registered
  outputs. Address zero always reads zero and ignores writes. All enabled
  destinations including zero must be distinct. Simulation assertions
  reject duplicate destinations and invalid addresses. Hardware relies on
  that precondition. Suppress writes during reset if a combinational bypass
  value will be consumed. The read and write networks use std.arbiter.OneHotMux.
* `packages.storage.table.DualTable<POLICY,SYNC_READ,BYPASS>` uses
  packages.updates.indexed.IndexedUpdate for a 6x16 table with two reads,
  two writes and bit masks. POLICY 0 rejects both writes to the same row,
  1 applies only port zero, 2 merges disjoint masks and rejects overlaps.
  Disabled requests never conflict. An empty mask still participates.
  `oob` and `conflict` describe the current writes. Ignore each out-of-range
  write independently. An out-of-range read returns zero with `invalid`
  aligned to data. Reset clears rows and registered responses.
* `packages.storage.banks.StorageRam<MODE,BYPASS,D>` has two logical reads
  and two logical writes, 16x32, four byte enables and one-cycle response.
  `ren` and `wen` request. An asserted `rack` or `wack` accepts the
  corresponding request at this edge. Advance only accepted lanes, hold
  every other request stable and always consume `valid` responses.
  There is no response backpressure. Invalid response data is zero.
  Reset masks transfers and clears validity, preserving memory. Write each
  byte before reading it. No initial contents are guaranteed.

| MODE | Physical implementation | Peak per edge | Conflicts |
| --- | --- | --- | --- |
| 0 | two std.mem.ByteMaskedRam replicas, same write | 2R1W | writer 0 wins |
| 1 | even/odd std.mem.ByteMaskedRam banks | 2R2W | port 0 wins per bank per direction |
| 2 | external Sdp16x32x2 | 2R1W | writer 0 wins |

Fixed priority permits starvation under unbounded higher-priority traffic.
Each bank accepts a read and a write together even for the same word. The
underlying memory must return the old word, including on masked collisions.
The registered forwarding path merges only accepted bytes. The external
macro assumes one clock, rising-edge byte writes, independent synchronous
read enables, held disabled outputs and uninitialized storage and outputs.
`macro.py` implements the Syl extern-model protocol. `macro.sv` is its
portable synthesizable RTL counterpart. Neither establishes the collision
behavior, timing or resource use of a particular vendor macro.

## Replay

From the repository root with Python 3.10+, `sylc`, `iverilog`, `vvp` and
Yosys with Xilinx support on PATH, or an absolute SYLC environment override,
run the following after integrating the updates and DMA packages.

```sh
python3 cpu-lab/tests/storage/run_test.py --synth
```

Use `--only registers` or `--only ram` without those dependencies.
The seed defaults to 20261230. The runner compares a Python transaction
oracle with both native Syl and Icarus before and after edges and checks
negative cases. The DMA oracle exercises the selection network with four
independent clients, fixed and rotating priority, held grants and reordered
responses. Synthesis flattens internal tri-state selection and uses
`tribuf -logic` before `synth_xilinx -family xc7 -noiopad -noclkbuf`.
Counts include any registered read pipeline. They exclude physical routing.

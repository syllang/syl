# Parallax address boundaries

Run from the repository root with the Parallax sources present. Pass the local
limi tree at edf477ab351a471cc0e5e1f3272b2551a2f4f9df to verify the hashes
of the three reference files. No Scala build or network access is needed.

```sh
SYLC=sylc python3 -B cpu-lab/tests/bus/test_boundary.py --out /tmp/i9 --limi /path/to/limi
```

For the standalone W3 package select `--part generic`. The integrated W4
run also exercises `--part agu` and `--part product`. The classifier receives
real LD.BU, ST.B and LD.W instructions, including negative offsets and
misaligned word addresses. The device tests drive the aligned word address
separately, as it appears at each target after LSU alignment. A classification
alone never authorizes a transaction.

The reference paths below are relative to `hw/spinal/parallax`.

* CoreNSCSCC.scala lines 230–250 and 296–308 place two 4 MiB SRAMs at
  0x80000000 and 0x80400000. UART routing spans 0xbfd00000–0xbfd003ff.
* CoreNSCSCC.scala lines 447–451 and 554 supply a separate AGU range.
  components/lsu/AddressGenerationUnit.scala lines 121–123 and 253–255
  compare the effective address with **both endpoints inclusive**.
  From 0xbfd00400 through 0xc0100000 device ordering applies even though
  neither target routes these requests to UART.
* components/uart/UartAxiController.scala lines 128–129 and 224–231
  select the data or status register by bit 2. The product peripheral
  mirrors both registers through the 1 KiB window. It requires lane 0
  on data writes. The reference at lines 293–295 takes the low byte
  without checking WSTRB. Product fetches never consume UART data.

The generic AXI adapter intentionally implements offsets 0 and 4 only.
Compare the two saved CSV files using the byte address, operation and
mask. Each row records the input byte address, aligned bus address,
port, direction, byte enables, response, observed transfers and data.
One RAM transaction counts once even with a zero mask. UART transfers
count a TX launch or RX consumption. Status reads have no side effect.
The generic input keeps RX valid and returns 0x6d. The product uses a
real 8N1 frame at four clocks per bit and checks TX pin samples and FIFO
occupancy. Pin traces are sampled before each edge and replayed on RTL.

| Byte address | Generic AXI read | Product data read |
|---|---|---|
| 0xbfd00000 | RX on handshake | RX when present, otherwise zero |
| 0xbfd00004 | status | status including occupancy |
| 0xbfd003f8 | SLVERR | mirrored RX |
| 0xbfd003ff | SLVERR | mirrored status at aligned offset 0x3fc |
| 0xbfd00400 or 0xc0100000 | DECERR | error |

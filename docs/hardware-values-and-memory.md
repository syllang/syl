# Hardware Values and Memories

Syl models hardware bit vectors, structured wires, and addressable storage with explicit widths and deterministic two-state and four-state semantics. Compile-time `nat` expressions size ports, arrays, and memories during elaboration, while hardware types (`Bit`, `Bits<W>`, `UInt<W>`, `SInt<W>`, bundles, and fixed arrays) define exact physical bit layouts in both native simulation and emitted SystemVerilog.

## Literals, Width Math, and Interface Views

Hardware integer literals support widths up to 128 bits, whereas compile-time `nat` arithmetic and array dimensions evaluate in 64-bit unsigned arithmetic (`u64`). Decimal, hexadecimal (`0x`), binary (`0b`), and octal (`0o`) literals accept single underscores between digits for readability, and radix prefixes are case-insensitive—so `0xff_00`, `0B1111_1111_0000_0000`, and `65_280` all denote the same value. Every prefixed literal must include at least one digit after the prefix.

Five built-in compile-time functions compute bit widths and table sizes directly inside generic parameter defaults, vector widths, array lengths, and memory depths (for example, `[pow2(K)] UInt<max(1, clog2(D))>`):

- **`clog2(n)`** returns the smallest non-negative integer $k$ such that $2^k \ge n$, with both `clog2(0)` and `clog2(1)` evaluating to `0`. Because every hardware vector requires a strictly positive width (`W >= 1`), parameterize address buses that may target a single-entry memory as `UInt<max(1, clog2(DEPTH))>`.
- **`min(a, b)`** and **`max(a, b)`** return the smaller or larger of two `nat` values.
- **`pow2(n)`** computes $2^n$ for `n < 64`.
- **`is_pow2(n)`** returns a `bool` indicating whether `n` is an exact power of two (`false` when `n == 0`).

Directional views on an interface attach `.device` or `.host` to the interface type, appearing after any generic arguments—such as `Bus.device`, `Bus.host`, or `Bus<8>.host`.

## Arithmetic, Width Conversions, and Bit Packing

`SInt<W>` represents signed integers in two's complement. Arithmetic wraps modulo $2^W$, integer division truncates toward zero, and the remainder `%` takes the sign of the dividend. Emitted SystemVerilog wraps signed operands in explicit `$signed(...)` casts at each signed operation so bit slices and flattened bundle fields preserve their declared signedness.

| Expression | Hardware semantics |
| --- | --- |
| `SInt<8>(-8) / SInt<8>(2)` | `0xfc` (8-bit two's-complement `-4`) |
| `SInt<8>(-9) % SInt<8>(2)` | `0xff` (8-bit two's-complement `-1`) |
| `x >> n` | Arithmetic sign-extending shift for `SInt`; logical zero-filling shift for `UInt` and `Bits` |
| `x >>> n` | Arithmetic right shift replicating the most significant bit for every vector kind (`UInt` and `Bits` results remain unsigned for subsequent operations) |
| `not x` | Bitwise inversion on vectors; logical negation on `Bit` or `bool` |
| `<`, `<=`, `>`, `>=`, `==`, `!=`, `eq` | Yield a 1-bit `Bit` in hardware expressions and `bool` in compile-time expressions |

Type-reinterpreting casts and width adjustments separate bit-pattern reinterpretation from numerical extension:

- **`as_uint(x)`**, **`as_sint(x)`**, and **`as_bits(x)`** reinterpret the vector kind without altering the bit width or underlying bit pattern.
- **`zext<W>(x)`** and **`sext<W>(x)`** extend `x` to width `W` (`W >= current_width`) by filling high bits with zeros or copies of the most significant bit while preserving the input vector kind.
- **`truncate<W>(x)`** keeps the least significant `W` bits (`1 <= W <= current_width`) and preserves the input vector kind.
- **`resize<W>(x)`** adapts `x` to target width `W`, truncating when shrinking and extending when growing (sign-extending `SInt`, zero-extending `UInt` and `Bits`).

Structured hardware values serialize deterministically to and from flat bit vectors. `bits_of<T>()` computes the packed bit width of any `Bit`, vector, `enum`, `bundle`, or fixed-size array; `pack(x)` produces `Bits<bits_of<T>()>`, and `unpack<T>(bits)` reconstructs `T` from a `Bits` vector of that exact width. Bundles pack fields from most significant bit to least significant bit in declaration order, while fixed arrays place element `0` in the least significant bits.

```syl
bundle Header { kind: UInt<4>, payload: [2] UInt<8> }

cell ReadHeader(raw: in Bits<bits_of<Header>()>, offset: in UInt<3>,
                kind: out UInt<4>, window: out UInt<4>) {
    const HI: nat = 19
    const LO: nat = HI - 3
    kind := as_uint(raw[HI:LO])
    window := raw[offset +: 4]
}
```

Bit selection supports both static endpoint ranges and indexed part-selects:

- **`raw[HI:LO]`** selects an inclusive range between two compile-time constant bit indices.
- **`raw[base +: WIDTH]`** starts at bit `base` (constant or dynamic) and selects `WIDTH` bits toward the most significant end, where `WIDTH` is a positive compile-time constant. Any bit position extending past the immediate operand's width yields `X` in four-state simulation and `0` in two-state engines—for example, evaluating `x[15:8][i +: 8]` at `i = 6` places `x[15:14]` in the low two bits and fills the upper six bits with `X` (or `0` in two-state mode).

Hardware array indices accept `UInt`, `Bit`, or compile-time `nat` values. During elaboration, the bounds checker combines unsigned operand widths with static loop ranges (under constant addition and multiplication) to prove array accesses in-bounds, and validates expanded memory addresses and slices after width conversions.

## Memories, Lane-Masked Writes, and Firmware Images

Synchronous and combinational memories declare their depth and element type with `mem`, optionally paired with an inline constant image or an external hex file attribute:

```syl
cell Storage(clk: in Clock, en: in Bit, mask: in Bits<4>,
             addr: in UInt<2>, data: in UInt<32>, q: out UInt<32>) {
    @sv_attr("ram_style", "block")
    mem words: [4] UInt<32> = [0xdead_beef, 0, 0o77, 1_000_000]
    mem_write_masked(words, clk, en, mask, addr, data)
    mem_read_sync(words, clk, en, addr, q)
}
```

An inline initializer provides one constant word per address in ascending order (`0` through `DEPTH - 1`), supporting literals up to 128 bits as well as negative two's-complement values for signed elements. Accelerated two-state engines store words wider than 64 bits across separate low and high 64-bit banks.

Memory read and write intrinsics follow synchronous read-before-write semantics:

- **`mem_write_masked(words, clk, en, mask, addr, data)`** divides the word into `L` equal lanes controlled by a `Bits<L>` or `UInt<L>` write mask. Vector words must divide evenly by `L`, while array words take one mask bit per array element. Bit `0` of `mask` enables the least significant lane, and disabled lanes retain their stored bits.
- **`mem_read_sync(words, clk, en, addr, q)`** registers a synchronous read on `clk` when `en` is high. When a read and write hit the same address on the same active clock edge, `q` samples the pre-write word.
- **`mem_read_comb(words, addr)`** performs an asynchronous combinational lookup. Constant memory addresses are verified statically to lie strictly below `DEPTH`.

### Loading Hex Images and Runtime Overlays

For external firmware or lookup tables, annotate the declaration with `@mem_init_file("fw.hex")`:

```text
@mem_init_file("fw.hex") mem words: [4] UInt<32>
```

SystemVerilog emission lowers this binding to `initial $readmemh("fw.hex", words);`, and native simulation resolves relative paths from the process's working directory. Hex files list whitespace-separated hexadecimal words, with optional `@address` directives that reposition the hexadecimal word cursor. For instance, the image below populates addresses `0`, `1`, and `3`:

```text
dead_beef 00000000
@3 0000002a
```

Unwritten addresses keep their default initial state (`X` in four-state simulation, `0` in two-state engines). You can also layer hex patches onto any memory before cycle `0` without editing the design:

- **CLI**: pass `--mem-init Storage.words=patch.hex` (for example, `sylc sim Storage.syl --top Storage --cycles 1 --mem-init Storage.words=patch.hex`). Repeat `--mem-init` to apply multiple overlays in order; an unambiguous short memory name may be used in place of the full hierarchical path.
- **Rust API**: pass the hex image string contents (not a file path) to `SimDesign::load_memory_hex` prior to building an execution engine, or to `Simulator::load_memory_hex` on a live reference simulator followed by `eval_comb()` to refresh combinational read ports. If a hex string fails validation, the existing memory image remains unmodified.

### SystemVerilog Synthesis Attributes

`@sv_attr` attaches synthesis and place-and-route attributes directly to cells, registers, signals, and memories. A single argument (`@sv_attr("keep")`) emits `(* keep *)`, while a key-value pair (`@sv_attr("async_reg", "true")`) emits `(* async_reg = "true" *)`. Multiple `@sv_attr` annotations may be stacked on the same declaration. Keys must be simple identifiers that do not collide with SystemVerilog keywords, and attribute values must omit control characters as well as the `(*` and `*)` delimiters.

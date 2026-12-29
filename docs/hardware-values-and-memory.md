# Hardware values and memories

## Literals and parameters

Hardware literals accept up to 128 bits. Compile-time `nat` arithmetic and
array dimensions use `u64`. Decimal, hexadecimal (`0x`), binary
(`0b`) and octal (`0o`) accept one underscore between digits. Prefixes are
case insensitive. For example, `0xff_00`, `0B1111_1111_0000_0000` and
`65_280` are equal. A prefix needs at least one digit.

`clog2(n)` returns the smallest nonnegative exponent whose power of two
is at least `n`. Both `clog2(0)` and `clog2(1)` return zero. A hardware
vector needs a positive width. Use `UInt<max(1,clog2(DEPTH))>` when a
one-entry memory is possible. `min(a,b)` and `max(a,b)` select natural
numbers. `pow2(n)` requires `n < 64`. `is_pow2(n)` returns a boolean and
is false for zero. These functions can appear in generic defaults and
natural-number functions can also appear in array lengths, memory depths
and vector widths, as in `[pow2(K)] UInt<max(1,clog2(D))>`.

A view of a non-generic interface can be written as `Bus.device` or
`Bus.host`. Generic views use the same suffix, as in `Bus<8>.host`.

## Arithmetic and bit operations

`SInt<W>` uses two's complement. Integer division rounds toward zero and
the remainder has the dividend's sign. Arithmetic wraps at the hardware
width. The RTL uses explicit signed casts at signed operations, so a
slice or flattened bundle field can carry its declared signed meaning.
An explicit `>>>` on `UInt` or `Bits` still returns an unsigned result
for subsequent comparisons and arithmetic.

| Expression | Hardware result |
| --- | --- |
| `SInt<8>(-8) / SInt<8>(2)` | `0xfc`, the encoding of −4 |
| `SInt<8>(-9) % SInt<8>(2)` | `0xff`, the encoding of −1 |
| `x >> n` | Sign fill for `SInt`, zero fill for `UInt` and `Bits` |
| `x >>> n` | Replicate the most significant bit for every vector kind |
| `not x` | Invert every vector bit, or negate a single bit or boolean |
| `<`, `<=`, `>`, `>=`, `==`, `!=`, `eq` | One `Bit` in hardware. Software comparisons use `bool` |

`as_uint(x)`, `as_sint(x)` and `as_bits(x)` preserve the bit pattern and
width. `zext<W>(x)` and `sext<W>(x)` preserve the input vector kind and
extend with zeroes or copies of the most significant bit. They accept
equal or greater widths. `truncate<W>(x)` keeps the low `W` bits and
accepts equal or smaller positive widths. `resize<W>(x)` truncates when
shrinking and uses sign extension only for `SInt` when growing.

`bits_of<T>()` computes the packed width of a bit, vector, enum, bundle
or fixed array. `pack(x)` returns `Bits` of that width. `unpack<T>(bits)`
requires exactly that many bits and preserves the underlying encoding.
Bundle fields are ordered from most to least significant in declaration
order. Array element zero occupies the least significant bits.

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

`[HI:LO]` includes both constant endpoints. `[base +: WIDTH]` starts at
bit `base` and selects toward the most significant bit. Its width is a
positive compile-time constant. A four-state simulation returns X for
any bit beyond the immediate input. For example, at `i = 6` the result of
`x[15:8][i +: 8]` has six unknown high bits and `x[15:14]` in its low bits.
Two-state engines fill the missing bits with zeros. Hardware array indices
may be `UInt`, `Bit` or a compile-time `nat`. The checker uses unsigned widths
and static loop ranges with constant addition or multiplication to prove
bounds, and checks expanded memory addresses and slices after conversions.

## Lane writes and initialization

```syl
cell Storage(clk: in Clock, en: in Bit, mask: in Bits<4>,
             addr: in UInt<2>, data: in UInt<32>, q: out UInt<32>) {
    @sv_attr("ram_style", "block")
    mem words: [4] UInt<32> = [0xdead_beef, 0, 0o77, 1_000_000]
    mem_write_masked(words, clk, en, mask, addr, data)
    mem_read_sync(words, clk, en, addr, q)
}
```

An inline image has one constant word per address in ascending order.
Words support up to 128 literal bits, including negative two's complement
initializers for signed elements. The accelerated engines use separate
64-bit banks for the low and high parts of a wide word.
A `Bits<L>` or `UInt<L>` mask controls `L` equal lanes. A vector word
must divide evenly into lanes, and an array word requires one mask bit
per element. Bit zero enables the least significant lane. Disabled lanes
retain their data. A simultaneous synchronous read samples the old word.
Use `mem_read_comb(words, addr)` for a combinational read. Constant
addresses must be smaller than the depth.

To load firmware instead, declare a memory with
`@mem_init_file("fw.hex") mem words: [4] UInt<32>`. The generated RTL
uses `initial $readmemh("fw.hex", words);`. Relative file paths are
resolved from the simulator's working directory. A hex image contains
whitespace-separated hexadecimal words. `@address` moves the write
cursor to a hexadecimal address. The following image writes addresses
zero, one and three.

```text
dead_beef 00000000
@3 0000002a
```

Use `sylc sim Storage.syl --top Storage --cycles 1 --mem-init Storage.words=patch.hex`
to overlay a file before the first cycle. Repeat the flag to apply more
patches in order. A unique memory name works in place of a full path.
Rust callers pass the **contents** of the image to
`SimDesign::load_memory_hex` before creating any engine, or to
`Simulator::load_memory_hex` for a live reference simulation. Call
`eval_comb()` to observe updated asynchronous reads. Invalid input
leaves the previous image intact. Unspecified words retain their initial
state, which defaults to X in four-state simulation and zero in two-state
simulation.

`@sv_attr("keep")` emits `(* keep *)`. A second string gives the
attribute value, as in `@sv_attr("async_reg", "true")`. Attributes can
be repeated on cells, registers, signals and memories. The key must
be a simple identifier other than a SystemVerilog keyword. Values cannot
contain control characters or the attribute delimiters `(*` and `*)`.

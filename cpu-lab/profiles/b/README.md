# Build a downstream B profile

Start in your initialized project, with the installed `sylc` and
`syl-assembly` in PATH. No generated files need copying.

```sh
export CPU_LAB="$PWD"
profile=profiles/b/v0.profile
syl-assembly build "$profile" build/v0
syl-assembly verify "$profile" build/v0
syl-assembly explain "$profile" rv.ADD4
syl-assembly complete "$profile" rv.
syl-assembly build profiles/b/p0.profile build/p0
syl-assembly build profiles/b/dma.profile build/dma
```

Each output contains the ordinary source root `src`, the endpoint plan
`plan.json`, declaration locations `origins.json`, `instance.json`,
`design.sv`, its `rtl.json` source map and a digest record `build.json`.
Run `sylc sim --instance instance.json --package-root src --interactive src/top.syl`
from the output directory. Keep a different output directory for each profile.
Use `syl-assembly definition PROFILE OUT src/bindings/v0.syl LINE` with a
one-based line number. Edit original declarations only.
`syl-assembly rename PROFILE OUT rv.ADD4 rv.SIMD` performs a checked rename.
A package shared by sibling profiles cannot be renamed by this command.

## Change an installation

Each profile imports versioned sibling packages with `use NAME VERSION`.
An `install` record assigns a local ID to an operation, implementation and
host site. Remove the `install high` line to keep ADD4 only on early0.
Each imported op requires at least one installation. When removing its last
installation, also remove the op or the package that requires it.
To add an independent V0 operation, create `extensions/example.syl` with a map.

```syl
map logic32(a: UInt<32>, b: UInt<32>) -> UInt<32> = a xor b
```

Create `profiles/b/example.pkg` with its declarations.

```text
package example 1
source extensions/example.syl
op example.XOR fe00707f 0000300b 2 gpr
unit example.logic map extensions.example.logic32 0 wait
```

Add these lines in `profiles/b/v0.profile`.

```text
use example 1
install xor0 example.XOR example.logic early0
install xor1 example.XOR example.logic early1
```

After inspecting package or hardware edits refresh the selected lock with
`syl-assembly lock "$profile"`, then build again. For the shared multiplier,
change the depth in `mul.pkg` from 1 to 3 and refresh both CPU locks.
Profile-only edits such as read delay and DMA policy need no lock refresh.
`generate` permits experimental unlocked source generation without compiler
checks. Final checks require `build` and `verify`.

V0 supports several disjoint map operations per lane. P0 has one shared
map path, so both admission sites must use the same map and op. The ISA
package supplies extension encodings. Base instructions are reserved.
DMA channel numbers must be dense from zero. The memory offer names the
port, capacity (one), minimum read latency, round or fixed policy and
priority. Smaller priority values win among eligible offers. Ties fail.

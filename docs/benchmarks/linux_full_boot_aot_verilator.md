# RISC-V Linux 完整启动 AOT 仿真与 Verilator 5.052 PGO

在 Ryzen 9 7950X 独占核（`CPU 11`，SMT 兄弟 `CPU 27` 空闲）上，Syl `cpu-aot`（融合单遍批内核 `syl_run_v1`）在 64 位 RV64GC 完整 Linux 启动（`SystemCore`，含 Sv39 MMU、PMP、CLINT、UART 与 SimpleBus）的两档硬件缓存配置下均快于单线程两阶段 PGO 编译的 Verilator 5.052。主测 7 组交替 AB/BA 配对的中位热执行墙钟为 `14.213 s` 对 `35.679 s`（`CACHE=true`，**`2.51×`** [`2.5075×`]，吞吐 `7.34` 对 `2.93 Mcycles/s`）与 `11.481 s` 对 `29.280 s`（`CACHE=false`，**`2.56×`** [`2.5587×`]，吞吐 `7.48` 对 `2.93 Mcycles/s`）；独立留出 Linux 镜像 3 组配对复现 **`2.49×`**（`2.4880×`）与 **`2.56×`**（`2.5592×`）。冷 AOT 编译耗时 `886.5 ms` / `879.8 ms`，热区 `.text.hot` 小于 `24.5 KiB`。全部详测与留出集均与 Verilator 逐字节一致，零 ISA、MMU、外设或异常快捷方式。[原始数据](linux_full_boot_aot.json)

## 完整启动吞吐与墙钟

热执行覆盖从初态装入、4 拍复位到 Linux 经 MMIO 关机（`0x5555`，终端 PC `0x80000144`）的全程，包含在线设备响应、UART 捕获与滚动摘要。每组按 AB/BA 交替顺序独立启动进程，单组倍率为 `Verilator hot_ns / Syl hot_ns`。

### 主测工作负载（7 组 AB/BA）

| 配置 | 仿真拍数 | 退休指令 | 异常次数 | 64 位摘要 | Verilator PGO 中位 | Syl AOT 中位 | Verilator 吞吐 (Mcycles/s) | Syl 吞吐 (Mcycles/s) | 倍率中位 [最小, 最大] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `CACHE=true` | 104,366,159 | 18,658,585 | 5,412 | `17591242805629453572` | 35.679 s | **14.213 s** | 2.93 | **7.34** | **2.51×** (`2.5075×`) [`2.483×`, `2.536×`] |
| `CACHE=false` | 85,931,043 | 19,152,409 | 5,283 | `15696954772455535471` | 29.280 s | **11.481 s** | 2.93 | **7.48** | **2.56×** (`2.5587×`) [`2.541×`, `2.570×`] |

### 独立留出工作负载（3 组 AB/BA）

留出集复用已锁定的二进制与 AOT 缓存，不重新调参或编译。`CACHE=true` 第 0 组出现一次宿主页分配抖动（`19.091 s`），第 1、2 组分别为 `13.935 s`（`2.4929×`）与 `13.969 s`（`2.4880×`），3 组均原样保留于原始数据中。

| 配置 | 仿真拍数 | 退休指令 | 异常次数 | 64 位摘要 | Verilator PGO 中位 | Syl AOT 中位 | Verilator 吞吐 (Mcycles/s) | Syl 吞吐 (Mcycles/s) | 倍率中位 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `CACHE=true` | 101,966,327 | 18,187,523 | 5,321 | `14028576751579220435` | 34.755 s | **13.969 s** | 2.93 | **7.30** | **2.49×** (`2.4880×`) |
| `CACHE=false` | 83,531,093 | 18,615,521 | 5,192 | `961591762286322233` | 28.516 s | **11.159 s** | 2.93 | **7.49** | **2.56×** (`2.5592×`) |

## 冷编译、代码体积与 Zen 4 PMU 画像

### 编译耗时与可执行代码体积

Syl AOT 仅从已有设计前端单遍生成 C 并以 Clang 22 编译链接，无需训练运行；Verilator PGO 需经 `sylc` 生成 SystemVerilog、`verilator` 转译、插桩构建（`-fprofile-generate`）、独立 Linux 启动训练与二遍编译（`-fprofile-use`），下表同时给出单遍 `-O3` 构建耗时作参考。Syl 热区 `.text.hot` 将 `syl_full_memo_0`、`syl_run_v1` 与 `syl_ram_get` 紧凑排布于同一 `2 MiB` 透明大页匿名 RX slab 内，总足迹低于 Zen 4 `32 KiB` L1I 容量。

| 配置 | 引擎 | 冷编译 / 构建 (ms) | 热缓存加载 (ms) | `.text` 总字节 | `.text.hot` 足迹 (`syl_run_v1`) |
|---|---|---:|---:|---:|---:|
| `CACHE=true` | Syl `cpu-aot` | 886.5（含前端 1,607.5） | 135.2 | 80,322 B | 24,245 B / 23.68 KiB（span 23.74 KiB；`syl_run_v1` 19,852 B） |
| `CACHE=true` | Verilator PGO | 92,010.4（单遍 `-O3` 12,403.9） | — | 281,771 B | — |
| `CACHE=false` | Syl `cpu-aot` | 879.8（含前端 1,600.5） | 124.3 | 78,648 B | 23,836 B / 23.28 KiB（span 23.34 KiB；`syl_run_v1` 19,443 B） |
| `CACHE=false` | Verilator PGO | 84,760.0（单遍 `-O3` 12,427.0） | — | 280,691 B | — |

### 扣除启动校准后的 Zen 4 硬件 PMU

全部 7 组配对均以 `perf_event_open` 采集 `run_pct = 100.00%` 的零复用硬件计数器（第 0–5 组采 `core` 组，第 6 组采 `mem` 组），并扣除同组 `limit=1` 启动校准计数后除以仿真总拍数。核心组指标取代表性中位对（`CACHE=true` 第 1 对、`CACHE=false` 第 0 对），缓存组取第 6 对，所有 7 对原始校准值见 JSON。

| 指标（每仿真拍） | Verilator PGO (`CACHE=true`) | Syl AOT (`CACHE=true`) | 比值 | Verilator PGO (`CACHE=false`) | Syl AOT (`CACHE=false`) | 比值 |
|---|---:|---:|---:|---:|---:|---:|
| x86-64 指令数 | 6,514.1 | **3,082.7** | 0.473× | 6,628.7 | **3,016.7** | 0.455× |
| 宿主 CPU 周期 | 1,812.8 | **716.5** | 0.395× | 1,797.1 | **702.7** | 0.391× |
| IPC（指令 / 周期） | 3.594 | **4.302** | 1.197× | 3.689 | **4.293** | 1.164× |
| 分支误预测 | 1.2246 | **0.2984** | 0.244× | 1.0213 | **0.2533** | 0.248× |
| L1I 读缺失 | 0.2658 | **0.0056** | 0.021× | 0.5016 | **0.0058** | 0.012× |
| L1D 读缺失 | 0.1384 | 0.5502 | 3.975× | 0.1177 | 5.4981 | 46.713× |

与 Verilator PGO 相比，Syl AOT 将每拍动态指令数压减 **52.7%–54.5%**，L1I 读缺失下降 **47×–86×**，分支误预测下降 **4.0×–4.1×**，宿主 IPC 提升至 **4.30**，使每拍宿主周期减少 **60.5%–60.9%**。`CACHE=false` 下的 L1D 读缺失主要来自 64 MiB 客户机 DRAM 访问频率加倍（总线事务占比从 15.09% 升至 33.09%），在 `syl_run_v1` 无分支内联访问下被乱序引擎与高 IPC 吸收。

## 分层优化消融轨迹

下表记录在同机独占 `CPU 11` 上从初始 W4 GCC 基线演进至最终 `ef576a1d` 的逐层增益。相对 W4 基线，总运行时间分别缩短 **68.8%**（`3.20×`）与 **72.0%**（`3.57×`）。

| 阶段 | `CACHE=true` 墙钟 | vs Verilator PGO | `CACHE=false` 墙钟 | vs Verilator PGO | 校准 PMU 摘要（`true` / `false`） |
|---|---:|---:|---:|---:|---|
| Verilator 5.052 (`-O3` + GCC PGO) | 35.679 s | 1.0000× | 29.280 s | 1.0000× | `6,514 / 6,629` insn/cyc · `IPC 3.59 / 3.69` · `L1I miss 0.266 / 0.502` |
| Layer 0：W4 GCC 16 基线 | 45.517 s | 0.791× | 40.954 s | 0.712× | `7,220 / 8,141` insn/cyc · `IPC 3.14 / 3.24` · `L1I miss 3.648 / 5.555` |
| Layer 2：Milestone 1（DFG + ICO + Clang 22） | 22.918 s | 1.5558× | 20.697 s | 1.4325× | `4,586 / 4,727` insn/cyc · `IPC 3.97 / 3.74` · `L1I miss 0.165 / 0.378` |
| Layer 3.1：多区域闭合锥记忆化 + 边沿自保持门控 | 19.437 s | 1.8504× | 18.271 s | 1.6134× | `3,952 / 4,140` insn/cyc · `IPC 4.05 / 3.72` · `L1I miss 0.116 / 0.214` |
| **Layer 3.2：单遍切点融合 `syl_run_v1` + `.text.hot` + 2 MiB THP Slab** | **14.213 s** | **2.5075×** | **11.481 s** | **2.5587×** | **`3,083 / 3,017` insn/cyc · `IPC 4.30 / 4.29` · `L1I miss 0.0056 / 0.0058`** |

各层核心机制如下：

1. **Layer 2（`FastOp` 位级 DFG 优化 + `syl_ico` 反馈切片 + Clang 22）**：基于 `[BitOrigin; 64]` 的前向常量/掩码/别名折叠、CSE/GVN、拼接-截取直通与后向死操作消除将 `syl_full` 定义数由 `16,934` 降至 `4,415`（`-73.9%`）；自动切分仅依赖总线应答的组合反馈切片 `syl_ico`（`1,013` 个操作），消除相位二 93.4% 的冗余重算，并将 `143/161` 个 `full -> edge` 私有传递槽局部化；换用 Clang 22（`-O3 -march=native -fno-plt -fno-semantic-interposition -fno-stack-protector -nostdlib -fvisibility=hidden`）显著削减栈溢出与分支，并消除板端时钟分频除法。
2. **Layer 3.1（多区域闭合锥前缀记忆化 + `[BitOrigin; 64]` 边沿自保持门控）**：对互不相交的纯状态闭合 SSA 锥执行根键缓存并将未命中路径外提冷区，自动识别 2 键 RISC-V 指令译码锥（`{p[417..418]}`，`930` 定义，命中率 `82.1%`）与 15 键静态 PMP 锥（`{p[804..818]}`，`915` 定义，命中率 `99.99998%`）；利用 `[BitOrigin; 64]` 精确位恒等分析为 `48/76` 个标量时序寄存器生成 `25` 组共享使能的自保持门控，并将复位逻辑外提至 `syl_edge_cold`。
3. **Layer 3.2（单遍请求-应答切点 + `comb -> edge` SSA 融合 + `syl_run_v1` 批内核 + `.text.hot` 与 2 MiB THP Slab）**：编译器静态验证 `ReqAncestors ∩ ResponseDescendants = ∅`，在单遍组合拓扑中以内联 DRAM 探测为界划分前缀与后缀，并在发射期强制 `memo_checked` 支配关系；将 `114 / 111` 个已发布组合字通过 SSA 直接前递入边沿阶段，消除跨阶段内存往返与每拍 Rust/FFI 边界开销；生成按 `TRACE=0/1` 编译期特化的 C 多拍批内核 `syl_run_v1`（热路径）与 `syl_run_trace`（冷路径），配合无分支 8 字节掩码（`BZHI`）DRAM 读与仅针对异常退出的 `valid && __builtin_expect(..., 0)` 冷分支提示，最终将 `< 24.5 KiB` 的 `.text.hot` 装入 `2 MiB` `MADV_HUGEPAGE` 匿名 RX slab。

## 测量方法、等价性验证与复现

- **硬件与工具链**：AMD Ryzen 9 7950X（Zen 4 / `znver4`，每核 `32 KiB` L1I + `32 KiB` L1D、`1 MiB` L2），Linux 7.2.6。测量框架固定于 `CPU 13`，所有被测子进程固定于独占 `CPU 11`，同物理核 SMT 兄弟 `CPU 27` 保持空闲。Syl 使用 Rust 1.96.0（`-C target-cpu=native`）与 Clang 22.1.8；Verilator 5.052 使用 `--threads 1 --assert -O3 --x-initial 0 --x-assign 0`、GCC 16.2.1（`-O3 -march=native -std=c++17`）及独立 Linux 启动训练的两阶段 PGO。
- **零语义捷径**：两端仿真同一 `cores.privileged.system.SystemCore`（`EXT=false, F=false, D=false`，W4 RTL 档案），均以显式全零两态初值并开启全部断言，完整执行 64 MiB 物理内存（基址 `0x80000000`）、Sv39 页表遍历、PMP 权限检查、CLINT/UART/关机 MMIO 与全部陷入返回，无任何指令集、MMU、外设或异常快捷方式。
- **逐字节详测等价性**：主测与留出集在 `CACHE=true` 与 `CACHE=false` 两档下均通过 `detail` 模式逐字节比对，`events.bin`、`traps.bin`、`chunks.txt`、`raw.bin` 与 `uart.bin` 五类产物与 Verilator 5.052 PGO 100% 相同；另在每档前 `65,568` 拍开启非空 `raw.bin` 窗口交叉核对，全部五类文件同样逐字节一致。
- **故障注入与回归验证**：通过 `cpu-lab/native-sim/test_faults.py` 在 JIT `requests`、标量 AOT `full` 与融合 AOT `full` 三条路径上各运行 24 组注入（覆盖 DRAM 读位翻转、时钟提前、UART 重复字节、事件截断与非法访问，含见证拍与四项负对照），共 **72 份**原生摘要全部通过；`syl_sim` 与板端 AOT 单元测试及集成测试合计 **169 项**全部通过。

在仓库根目录执行以下命令即可构建二进制、校验输入、运行详测等价性与热执行基准，以及执行故障注入回归（将 `$IMAGES` 替换为包含六个 Linux 启动文件的目录，`$VER_TRUE` 与 `$VER_FALSE` 替换为两档 Verilator PGO 可执行文件，`$OUT` 与 `$AOT_DIR` 替换为仓库外的输出与 `0700` 权限缓存目录）：

```sh
export RUSTFLAGS='-C target-cpu=native'
cargo build --locked --release -p syl-linux-board --features aot
python3 cpu-lab/native-sim/verify_inputs.py cpu-lab "$IMAGES"
mkdir -m 700 -p "$AOT_DIR"
SYL_BOARD_AOT_DIR="$AOT_DIR" SYL_BOARD_DEVICE=direct SYL_BOARD_OPT='' \
  target/release/syl-linux-board cpu-lab true full "$IMAGES" "$OUT/detail-true" 150000000 detail
SYL_BOARD_AOT_DIR="$AOT_DIR" SYL_BOARD_DEVICE=direct SYL_BOARD_OPT='' \
  taskset -c 11 target/release/syl-linux-board cpu-lab true full "$IMAGES" "$OUT/hot-true" 150000000 hot
python3 cpu-lab/native-sim/tests/test_aot.py target/release/syl-linux-board cpu-lab "$IMAGES" "$OUT/aot-test" --blocks 16
python3 cpu-lab/native-sim/test_faults.py cpu-lab "$IMAGES" "$VER_TRUE" "$VER_FALSE" "$OUT/faults"
```

# RISC-V Linux 完整启动 AOT 仿真与 Verilator 5.052 PGO

完整操作系统启动是衡量周期精确（cycle-accurate）RTL 仿真器真实性能的终极标尺：上亿拍连续执行横跨深层控制流、Sv39 多级页表遍历、物理内存保护（PMP）检查、定时器中断与外设 MMIO 陷入，任何针对局部微基准的启发式捷径都会在全系统负载下暴露无遗。

在 AMD Ryzen 9 7950X 独占物理核（固定于 `CPU 11`，同核 SMT 兄弟 `CPU 27` 空闲）上，我们对 64 位 RV64GC 全系统核心 `SystemCore`（含 Sv39 MMU、PMP、CLINT、UART 与 SimpleBus）运行完整 Linux 内核启动，对比 Syl `cpu-aot`（融合单遍批内核 `syl_run_v1`）与经单线程两阶段 PGO 训练编译的 Verilator 5.052：

- **主测工作负载（7 组交替 AB/BA 配对）**：在开启硬件缓存（`CACHE=true`）下，Syl AOT 中位热执行耗时 **`14.213 s`**，相较 Verilator PGO 的 `35.679 s` 加速 **`2.51×`**（`2.5075×`，吞吐 **`7.34`** 对 `2.93 Mcycles/s`）；在关闭硬件缓存（`CACHE=false`）下，Syl AOT 耗时 **`11.481 s`**，相较 Verilator PGO 的 `29.280 s` 加速 **`2.56×`**（`2.5587×`，吞吐 **`7.48`** 对 `2.93 Mcycles/s`）。
- **独立留出工作负载（3 组交替 AB/BA 配对）**：直接复用锁定的二进制与 AOT 缓存运行另一组独立 Linux 镜像，分别复现 **`2.49×`**（`2.4880×`）与 **`2.56×`**（`2.5592×`）加速。
- **亚秒级冷编译与 L1I 常驻热区**：Syl AOT 无需 PGO 训练运行，冷编译仅耗时 `886.5 ms` / `879.8 ms`（较 Verilator PGO 构建快近百倍），且核心热区 `.text.hot` 总体积控制在 `24.5 KiB` 以内，完整常驻 Zen 4 的 `32 KiB` L1 指令缓存。

全部主测与留出集在完整启动过程中未采用任何 ISA、MMU、外设或异常语义捷径，详测模式导出的五类跟踪与串口产物与 Verilator 5.052 逐字节一致。完整采样记录见[原始数据](linux_full_boot_aot.json)。

## 完整启动吞吐与墙钟对比

热执行计时覆盖从初态装入、4 拍同步复位直至 Linux 内核完成启动并向关机 MMIO 地址写入 `0x5555`（终端 PC `0x80000144`）的完整生命周期，期间同步执行在线设备总线响应、UART 字节捕获与滚动 64 位输出摘要。为消除宿主机热漂移与调度偏置，每组配对均按 AB/BA 交替顺序在全新进程中独立运行，单组加速比按 `Verilator hot_ns / Syl hot_ns` 计算。

### 主测工作负载（7 组 AB/BA）

| 配置 | 仿真拍数 | 退休指令 | 异常次数 | 64 位摘要 | Verilator PGO 中位 | Syl AOT 中位 | Verilator 吞吐 (Mcycles/s) | Syl 吞吐 (Mcycles/s) | 倍率中位 [最小, 最大] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `CACHE=true` | 104,366,159 | 18,658,585 | 5,412 | `17591242805629453572` | 35.679 s | **14.213 s** | 2.93 | **7.34** | **2.51×** (`2.5075×`) [`2.483×`, `2.536×`] |
| `CACHE=false` | 85,931,043 | 19,152,409 | 5,283 | `15696954772455535471` | 29.280 s | **11.481 s** | 2.93 | **7.48** | **2.56×** (`2.5587×`) [`2.541×`, `2.570×`] |

### 独立留出工作负载（3 组 AB/BA）

留出集旨在验证编译期优化对未见工作负载的泛化能力：实验直接加载主测阶段生成的二进制与 AOT 产物，不做任何重新编译或参数调整。`CACHE=true` 第 0 组采样中宿主机发生一次页分配抖动（Syl 耗时 `19.091 s`），第 1、2 组随即恢复稳态，分别为 `13.935 s`（`2.4929×`）与 `13.969 s`（`2.4880×`）；三组样本均未剔除，原样保留于 JSON 数据中。

| 配置 | 仿真拍数 | 退休指令 | 异常次数 | 64 位摘要 | Verilator PGO 中位 | Syl AOT 中位 | Verilator 吞吐 (Mcycles/s) | Syl 吞吐 (Mcycles/s) | 倍率中位 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `CACHE=true` | 101,966,327 | 18,187,523 | 5,321 | `14028576751579220435` | 34.755 s | **13.969 s** | 2.93 | **7.30** | **2.49×** (`2.4880×`) |
| `CACHE=false` | 83,531,093 | 18,615,521 | 5,192 | `961591762286322233` | 28.516 s | **11.159 s** | 2.93 | **7.49** | **2.56×** (`2.5592×`) |

## 冷编译开销、指令足迹与 Zen 4 PMU 微架构画像

全系统 RTL 仿真的性能瓶颈通常并非算术吞吐，而是生成代码膨胀引发的 **L1 指令缓存（L1I）颠簸**与大量状态分支造成的**前端流水线停顿**。本节结合构建成本、机器码体积与硬件性能计数器（PMU），剖析 `2.5×` 加速背后的微架构成因。

### 编译耗时与可执行代码体积

Syl `cpu-aot` 从已完成具体化的硬件前端出发，单遍发射紧凑 C 内核并调用 Clang 22 编译链接，无需任何运行时画像采集。相比之下，Verilator PGO 需依次执行 `sylc` SystemVerilog 发射、`verilator` C++ 模型转译、插桩编译（`-fprofile-generate`）、一次完整 Linux 启动训练运行以及二阶段重编译（`-fprofile-use`）；下表同时列出 Verilator 单遍 `-O3` 构建耗时以供对照。

在代码布局上，Syl 将高频调用的 `syl_full_memo_0`、`syl_run_v1` 与 `syl_ram_get` 紧凑排布于 `.text.hot` 段，并映射至同一块 `2 MiB` 透明大页（THP）匿名可执行内存（RX slab）中，使整个仿真热循环的机器码足迹严格小于 Zen 4 单核 `32 KiB` L1I 容量。

| 配置 | 引擎 | 冷编译 / 构建 (ms) | 热缓存加载 (ms) | `.text` 总字节 | `.text.hot` 足迹 (`syl_run_v1`) |
|---|---|---:|---:|---:|---:|
| `CACHE=true` | Syl `cpu-aot` | 886.5（含前端 1,607.5） | 135.2 | 80,322 B | 24,245 B / 23.68 KiB（span 23.74 KiB；`syl_run_v1` 19,852 B） |
| `CACHE=true` | Verilator PGO | 92,010.4（单遍 `-O3` 12,403.9） | — | 281,771 B | — |
| `CACHE=false` | Syl `cpu-aot` | 879.8（含前端 1,600.5） | 124.3 | 78,648 B | 23,836 B / 23.28 KiB（span 23.34 KiB；`syl_run_v1` 19,443 B） |
| `CACHE=false` | Verilator PGO | 84,760.0（单遍 `-O3` 12,427.0） | — | 280,691 B | — |

### 扣除启动校准后的 Zen 4 硬件 PMU

主测全部 7 组配对均通过 `perf_event_open` 采集 `run_pct = 100.00%` 的零复用硬件计数器（第 0–5 组采集核心流水线 `core` 组，第 6 组采集缓存层次 `mem` 组）。每项计数均先行扣除同组 `limit=1` 空跑校准开销，再按仿真总拍数归一化为“每仿真拍”成本。下表核心指标取自中位代表对（`CACHE=true` 第 1 对、`CACHE=false` 第 0 对），缓存指标取自第 6 对，全部 7 对原始校准数据均收录于 JSON 文件中。

| 指标（每仿真拍） | Verilator PGO (`CACHE=true`) | Syl AOT (`CACHE=true`) | 比值 | Verilator PGO (`CACHE=false`) | Syl AOT (`CACHE=false`) | 比值 |
|---|---:|---:|---:|---:|---:|---:|
| x86-64 指令数 | 6,514.1 | **3,082.7** | 0.473× | 6,628.7 | **3,016.7** | 0.455× |
| 宿主 CPU 周期 | 1,812.8 | **716.5** | 0.395× | 1,797.1 | **702.7** | 0.391× |
| IPC（指令 / 周期） | 3.594 | **4.302** | 1.197× | 3.689 | **4.293** | 1.164× |
| 分支误预测 | 1.2246 | **0.2984** | 0.244× | 1.0213 | **0.2533** | 0.248× |
| L1I 读缺失 | 0.2658 | **0.0056** | 0.021× | 0.5016 | **0.0058** | 0.012× |
| L1D 读缺失 | 0.1384 | 0.5502 | 3.975× | 0.1177 | 5.4981 | 46.713× |

PMU 数据清晰揭示了两个层面的协同收益：

1. **工作量减半与前端零阻塞**：相较 Verilator PGO，Syl AOT 将每拍执行的 x86-64 动态指令数削减 **52.7%–54.5%**；同时得益于 `< 24.5 KiB` 的 `.text.hot` 足迹与冷热路径分离，L1I 读缺失骤降 **47×–86×**（每拍不足 `0.006` 次），分支误预测降低 **4.0×–4.1×**。前端供指瓶颈解除后，宿主核 IPC 从 `3.59–3.69` 跃升至 **`4.30`**，推动每拍宿主 CPU 周期数下降 **60.5%–60.9%**。
2. **乱序窗口隐藏客户机 DRAM 访存缺失**：在 `CACHE=false` 配置下，DUT 每次取指与访存都直接穿透至 64 MiB 客户机物理内存，总线有效事务占比由 `15.09%` 倍增至 `33.09%`，导致每拍 L1D 读缺失升至 `5.4981`。由于 `syl_run_v1` 将客户机 DRAM 读取内联为无分支位掩码序列，不依赖访存结果的独立逻辑得以在 Zen 4 宽乱序窗口内继续满吞吐推进，因此高 L1D 缺失率被 `4.29` 的高 IPC 完全吸收，墙钟吞吐反而达到 `7.48 Mcycles/s`。

## 分层优化消融轨迹

从早期 W4 GCC 16 基线演进至当前实现（提交 `ef576a1d`），Syl AOT 的性能并非依赖单一技巧，而是通过位级数据流精简、结构化锥记忆化与单遍批内核融合逐层叠加而成。在同机独占 `CPU 11` 上，总运行时间相对 W4 基线分别缩短 **68.8%**（`3.20×`）与 **72.0%**（`3.57×`）。

| 阶段 | `CACHE=true` 墙钟 | vs Verilator PGO | `CACHE=false` 墙钟 | vs Verilator PGO | 校准 PMU 摘要（`true` / `false`） |
|---|---:|---:|---:|---:|---|
| Verilator 5.052 (`-O3` + GCC PGO) | 35.679 s | 1.0000× | 29.280 s | 1.0000× | `6,514 / 6,629` insn/cyc · `IPC 3.59 / 3.69` · `L1I miss 0.266 / 0.502` |
| Layer 0：W4 GCC 16 基线 | 45.517 s | 0.791× | 40.954 s | 0.712× | `7,220 / 8,141` insn/cyc · `IPC 3.14 / 3.24` · `L1I miss 3.648 / 5.555` |
| Layer 2：Milestone 1（DFG + ICO + Clang 22） | 22.918 s | 1.5558× | 20.697 s | 1.4325× | `4,586 / 4,727` insn/cyc · `IPC 3.97 / 3.74` · `L1I miss 0.165 / 0.378` |
| Layer 3.1：多区域闭合锥记忆化 + 边沿自保持门控 | 19.437 s | 1.8504× | 18.271 s | 1.6134× | `3,952 / 4,140` insn/cyc · `IPC 4.05 / 3.72` · `L1I miss 0.116 / 0.214` |
| **Layer 3.2：单遍切点融合 `syl_run_v1` + `.text.hot` + 2 MiB THP Slab** | **14.213 s** | **2.5075×** | **11.481 s** | **2.5587×** | **`3,083 / 3,017` insn/cyc · `IPC 4.30 / 4.29` · `L1I miss 0.0056 / 0.0058`** |

各层的编译器与运行时机制如下：

1. **Layer 2：位级 `FastOp` DFG 精简、`syl_ico` 反馈切片与 Clang 22 后端**
   编译器基于 `[BitOrigin; 64]` 逐位追踪，对组合数据流图联合执行前向常量/掩码/别名折叠、公共子表达式与全局值编号（CSE/GVN）、拼接-截取直通化简以及后向死操作消除，将全量组合求值 `syl_full` 的 SSA 定义数从 `16,934` 压缩至 `4,415`（削减 **`73.9%`**）。针对总线握手形成的多相位评估需求，编译器自动切分出仅依赖外部总线应答的组合反馈切片 `syl_ico`（仅含 `1,013` 个操作），消除第二相位 **93.4%** 的冗余重算，并将 `143/161` 个 `full -> edge` 私有传递槽降级为栈内局部量。后端切换至 Clang 22（`-O3 -march=native -fno-plt -fno-semantic-interposition -fno-stack-protector -nostdlib -fvisibility=hidden`），大幅减少寄存器溢出与跳转开销，并消除了板端时钟分频的运行时整数除法。

2. **Layer 3.1：多区域闭合锥前缀记忆化与边沿自保持门控**
   在处理器微架构中，大段组合逻辑往往只受少量状态寄存器驱动并在多拍间保持稳定。编译器自动挖掘互不相交的纯状态闭合 SSA 锥，生成内联根键比对并将未命中重算路径外提至冷函数：在 `SystemCore` 上自动识别出 2 键 RISC-V 指令译码锥（根键 `{p[417..418]}`，覆盖 `930` 个定义，实测命中率 **`82.1%`**）与 15 键静态 PMP 权限锥（根键 `{p[804..818]}`，覆盖 `915` 个定义，实测命中率 **`99.99998%`**）。在时序提交阶段，编译器再次利用 `[BitOrigin; 64]` 位恒等分析识别寄存器自保持条件，为 `48/76` 个标量时序寄存器综合出 `25` 组共享使能门控，同时将仅在启动首 4 拍激活的复位树外提至 `syl_edge_cold`。

3. **Layer 3.2：单遍请求-应答切点、`comb -> edge` SSA 融合与 `2 MiB` 大页批内核**
   为彻底消除“组合求值 → 宿主设备回调 → 反馈重算 → 边沿提交”之间的跨函数内存往返与逐拍 Rust/FFI 调用税，编译器在静态证明总线请求祖先集与应答后代集互不相交（`ReqAncestors ∩ ResponseDescendants = ∅`）后，以单遍拓扑序在内联 DRAM 探测切点处将组合逻辑划分为前缀与后缀，并在代码发射期强制维护 `memo_checked` 支配关系。由此，`114`（`CACHE=true`）/ `111`（`CACHE=false`）个已发布的组合输出字不再写回中间缓冲区，而是作为 SSA 局部变量直接前递进入时钟边沿提交阶段。最终，编译器按 `TRACE=0/1` 编译期特化生成多拍 C 批内核 `syl_run_v1`（纯净热路径）与 `syl_run_trace`（详测冷路径），使用基于 `BZHI` 的无分支 8 字节掩码执行客户机 DRAM 读取，仅对异常退出条件标注 `valid && __builtin_expect(..., 0)`，并将不足 `24.5 KiB` 的 `.text.hot` 装入 `2 MiB` `MADV_HUGEPAGE` 匿名 RX slab，将 L1I 与 iTLB 缺失压至底噪。

## 测量方法、等价性验证与复现指南

- **宿主硬件与编译工具链**：实验运行于 AMD Ryzen 9 7950X（Zen 4 / `znver4` 架构，单核配备 `32 KiB` L1I、`32 KiB` L1D 与 `1 MiB` L2），内核为 Linux 7.2.6。测量驱动进程绑定于 `CPU 13`，所有被测仿真子进程均通过 `taskset` 独占绑定于 `CPU 11`，并保持同物理核另一硬件线程 `CPU 27` 空闲。Syl 使用 Rust 1.96.0（`-C target-cpu=native`）与 Clang 22.1.8；Verilator 5.052 使用 `--threads 1 --assert -O3 --x-initial 0 --x-assign 0`，搭配 GCC 16.2.1（`-O3 -march=native -std=c++17`）及基于独立 Linux 启动样本训练的两阶段 PGO。
- **全系统零捷径两态模型**：两端编译并仿真同一份 `cores.privileged.system.SystemCore` 设计（参数 `EXT=false, F=false, D=false`，W4 RTL 档案），统一采用显式全零两态初值并全程开启全部硬件断言，忠实执行 64 MiB 物理内存（基址 `0x80000000`）、Sv39 硬件页表遍历、PMP 物理地址权限检查、CLINT 定时器/软件中断、UART 收发、关机 MMIO 以及全部特权级陷入与返回逻辑。
- **逐字节详测等价性校验**：主测与留出集在 `CACHE=true` 与 `CACHE=false` 两档配置下均额外运行 `detail` 详测模式，产出的 `events.bin`、`traps.bin`、`chunks.txt`、`raw.bin` 与 `uart.bin` 五类二进制与文本记录同 Verilator 5.052 PGO 输出 100% 逐字节吻合；此外，在每档前 `65,568` 拍开启非空 `raw.bin` 逐拍快照窗口进行交叉核对，五类产物同样逐字节完全一致。
- **故障注入与回归覆盖**：为验证优化流水线不会掩盖任何微小的硬件状态偏差，`cpu-lab/native-sim/test_faults.py` 在 JIT `requests`、标量 AOT `full` 与融合 AOT `full` 三条执行路径上分别注入 24 组确定性硬件故障（涵盖 DRAM 读出位翻转、时钟周期提前、UART 重复字节、事件截断与非法地址访问，包含精确见证拍校验与四项负对照），合计 **72 份**原生摘要校验全部通过；`syl_sim` 核心与板端 AOT 的 **169 项**单元及集成测试亦全部通过。

在仓库根目录执行以下命令即可完成发布构建、启动镜像校验、详测逐字节生成、独占核热执行基准以及 AOT 与故障注入回归测试（请将 `$IMAGES` 替换为存放六个 Linux 启动镜像文件的目录，`$VER_TRUE` 与 `$VER_FALSE` 替换为两档 Verilator PGO 可执行文件路径，`$OUT` 与 `$AOT_DIR` 替换为仓库外的输出目录及权限为 `0700` 的 AOT 缓存目录）：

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

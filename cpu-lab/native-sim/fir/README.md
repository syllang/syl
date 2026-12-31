# T10 多速率 FIR 单流实验

本目录和独立 Cargo 示例 t10_fir 只用于功能检查和 pilot。没有正式配对、选优或留出入口。旧 11 节点环及 Linux 板级路径保持原样。这里测的是滤波器组，不能据此宣称 CPU、多核硬件或 Linux 提速。

## 电路与输入

tree.py 固定 c0593114645a06e921679ed6002deb2d1c9e6f81 的两个 Git 对象并验证本地文件。Rust 示例直接包含这两份源码。稀疏工作树须检出 examples/std/fixed.syl 与 examples/dsp/fir3.syl。真实 FixedFir3 实例按完全二叉树排列，每节点放一对低通和高通，共用 12 位有符号输入。原始低通系数为 (16,32,16)，高通为 (-16,32,-16)。boost 将各值翻倍，只复制三组纯组合选择。每次采样独立捕获系数，乘加后除 64，最近偶舍入并饱和到 [-2048,2047]。

低高两路的 valid 必须相同。每对保留第二、第四等有效结果，空拍不翻转相位。沿前观察。输入在 t 沿采样，结果在 t+2 沿前可见，经一级传输寄存器在 t+3 沿被子级采样。同步复位清空相位、历史、流水和传输，复位拍抑制输出。每条切边在双缓冲区持有原传输寄存器，读旧槽、写另一槽，所有块提交一次后同步。在一个线程中顺序执行相同分块使用相同槽位规则。五层的 31 对在 1/2/4/8 块下分别切 0/16/24/28 条边。每条边每拍送一个 u16，含 13 个有效位。这个字节计数未计缓存流量。

每拍小端 u16 的位 14、13、12 分别为 boost、reset、valid，位 11–0 为有符号原始样本。stream 使用种子 0x5eed1234 和仓库固定点测试的线性同余参数，每个输入取一次高 12 位减 2048，每 257 拍切换系数。四拍复位后，两层喂 128 个有效输入，五层喂 4096 个，末尾再排空 32 拍。每个叶端口分别有 32、128 个有效输出。stress 另含空拍、复位、极值和每九拍切换系数。reference.py 用层序独立整数模型检查。

## 分开执行

小型离线测试只用 Python 和 Git。后续真实执行需干净 Linux 小端工作树、离线 Cargo 缓存、Python 3.11+、Verilator 5、GNU make 和 C++17。RUN 在工作树外，脚本为每次执行新建专属子目录。CACHE 可选，只允许同依赖和同构建参数的受信任专属 Cargo 目标，需同卷 reflink。复用 threads/run.py 的依赖克隆，目标示例、RTL、模型和输出均重新生成。

```sh
D=cpu-lab/native-sim/fir
python3 -B "$D/tests/test_fir.py" -v
```

单核运行务必先验两层，再按新预算验五层。C 是已分配 CPU 号。所有线程都绑定到该逻辑 CPU，Verilator 只编译单线程，JIT 对所有切分同时检查顺序调度与原生工作线程调度。单核输出中的时间字段只供诊断。

```sh
ulimit -c 0
unset CARGO_ENCODED_RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_BUILD_BUILD_DIR MAKEFLAGS
export RUSTFLAGS="-C target-cpu=native"
taskset -c "$C" timeout -k 10s 360s python3 -B "$D/study.py" "$RUN/fir2" --depth 2 --cpus "$C" --cache "$CACHE"
taskset -c "$C" timeout -k 10s 600s python3 -B "$D/study.py" "$RUN/fir5" --depth 5 --cpus "$C" --cache "$CACHE"
```

通过后另行排程五层 pilot，用八个独占物理核并排除 SMT 同胞。显式 --pilot 才会构建等线程 Verilator 并跑 JIT 屏障剖析与双方 warmup。只对同一 N 的 parallel 与 Verilator 作功能比较，serial 是相同分块的单线程控制。每次使用前 N 核的共享掩码，允许组内迁移。

```sh
taskset -c "$CPUS" timeout -k 10s 600s python3 -B "$D/study.py" "$RUN/fir5-pilot" --depth 5 --cpus "$CPUS" --cache "$CACHE" --pilot
```

## 核验

- meta.json、commands.jsonl 和独立日志保留来源、有效编译命令与状态。每次外部模型调用限 30 秒，工具构建限 240 秒，Verilator 生成及 make 各限 90 秒。失败保留现场，不自动重测。
- detail 观察每拍堆序各节点的输入、相位、低高输出。两路原始结果在第 12 位带 valid，空拍保留寄存值。末层每个节点紧随两个经过下采样的最终输出。raw 用去掉内部探针的第二份模型再核全部叶输出，空拍发送零。rtl.bin 与 partI.bin 按各自范围逐拍小端 u16。偏差报告首个零基拍号、堆节点、字段和值。
- report.json 只在全部校验通过时写出。载荷、源码级复制和实际 JIT 代码大小分列。profile 记录每线程每拍到达与返回的纳秒对，barrierI.bin 按小端 u64 对排列，复算最后到达之前的等待与之后的释放耗时。Verilator 仅核对模型、上下文和任务数并保存警告。仍需调度轨迹才能说明各线程有效并行度。
- 叶校验用相同按时空位置加权的模 2^64 和，JIT 由叶拥有线程分算后在热区外相加，Verilator 由主线程计算。此差异、线程迁移、插桩成本、每线程 CPU 时间与 RSS 尚须另行量化。现有 warmup 不构成正式性能证据。

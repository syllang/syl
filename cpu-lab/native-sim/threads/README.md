# T10 单轨迹宿主线程实验

仅显式调用此目录与独立 Cargo example。默认后端和 Linux 入口没有改动。单线程关闭切分、复制和逐拍屏障。该表仅涉及合成环，不能用作 SystemCore、真实多核或 Linux 成绩。规模、运行时长和正式样本待剖析后确定。

## 排程后执行

使用干净的完整集成检出、已缓存的 Cargo 依赖、Linux 小端宿主、Python 3.11+、Verilator 5 和八个独占物理核心。CPUS 是按分配顺序逗号分隔的 CPU 编号。RUN 是有足够空间的仓库外独立目录。禁止复用结果目录。

```sh
T=cpu-lab/native-sim/threads
python3 "$T/tests/test_threads.py"
T10_CPUS="$CPUS" T10_TMP="$RUN" python3 "$T/tests/test_threads.py"
python3 "$T/run.py" "$RUN/ring-pilot" --cpus "$CPUS" --tiles 11 --depth 7 --cycles 31 --pilot
python3 "$T/run.py" "$RUN/ring" --cpus "$CPUS" --tiles "$M" --depth "$D" --cycles "$K"
```

默认只测分区与错误定位。设置 T10_EXAMPLE 为已锁定构建的 release 示例绝对路径时，额外运行 1/2/4/8 分区的逐拍整数参考和坏字节定位，可用 taskset 绑定单核做功能回归。T10_CPUS 单独启用八核测试。小规模集成测试在临时目录用 11 个节点验证非均匀切分、首末拍、跨环反馈及 Python 独立整数模型。另跑 pilot 留档。运行器默认每次重新构建隔离目标，功能 pilot 可显式传入 --pilot-target 指向同源、同工具链、同编译参数的独占 Cargo 缓存。此时只将 release 下的 .fingerprint、build 和 deps 用 GNU cp 的 --reflink=always 克隆至新目标，要求文件系统支持同卷 reflink。来源和目标路径、当前提交、锁文件和示例源码散列见 meta.json。外部 examples、模型和轨迹均不复制。仍执行 locked offline release 构建。运行器按 1/2/4/8 顺序串行执行。每项先核对 detail 全量序列，再独立做 JIT profile 和双方 warmup。pilot 在此结束。正式模式另跑新进程 AB/BA 七对，经 measure_stats.paired 判定是否增至十三对。仅取每对热区间的 Verilator/JIT 比。无自动配置选优。

## 可切边界

每个节点一枚 64 位寄存器。第 t 拍组合逻辑同时读取本地与左邻旧值，加入固定节点编号，再经过 D 级乘法和异或，使用由 t 派生的共享扇出信号。端口 tx 为复位选择前的 D 输入。第 0–3 拍寄存器清零，之后每拍各提交一次。无存储器、断言副作用或异步逻辑。分区器只适用本拓扑。零延迟跨块路径、多时钟、未知初值或设备回调需另证。

Verilator 使用未切分的同源 Syl，JIT 每线程拥有一份持久分区。主线程承担第 0 块。块末寄存器的新值经双缓冲给下一块，每拍一次屏障防止覆盖。复位时传零。环尾接回第 0 块。仅共享的纯组合扇出锥重复，每多一块增加 D 条 Syl 信号赋值，每条含一次乘与一次异或。报告区分源码重复赋值、按全量 settle 推出的源码求值次数、实际分区 comb 数与 JIT 代码字节。后端可能合并表达式，源码数量不代表机器指令数。link_payload_bytes 只计单向有用载荷，不含缓存一致性流量。

## 证据与限制

- meta.json、commands.jsonl 和独立日志记录 SHA、CPU 集合、工具、编译命令、状态及墙钟。taskset 约束进程和子线程共用同一组核，允许组内迁移。Verilator 要求模型、上下文和进程任务数均为 N，保存非致命警告并标记 UNOPTTHREADS。线程数 N 不能证明存在 N 份有效工作。调度警告、有效并行度、负载、温度、频率、RSS、编译选项仍须结合 S0 外层记录人工复核。
- 每档目录内的 rtl.bin 与 partI.bin 为逐拍、按节点升序、小端 u64。所有输出对 1/rtl.bin 逐字节比较，报零基拍号、节点与双方字节。用 commands.jsonl 对应 detail 的 cwd 和 argv 在新目录重放。每样本用相同的时空加权和作轻校验。计时覆盖从第 0 拍驱动到末次提交，JIT 取最早开始至最晚退出，不计编译、启动栅栏和线程回收。
- report.json 保留散列、规模、样本和分析。profile.workers 逐线程汇总。barrierI.bin 为每拍两个小端 u64，分别为进入与返回相对热起点的 ns，单线程空文件。每拍末到达减本线程到达计 idle_ns，返回减末到达计 release_ns，两者之和计 barrier_call_ns。这是墙钟分解，含抢占、计时与唤醒，不能视作纯同步指令开销。只对 JIT 插桩。无 Verilator 内部等待归因。profile 与 detail 均不参与速度统计。

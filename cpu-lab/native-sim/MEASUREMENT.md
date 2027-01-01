# SystemCore 单轨迹测量

此脚本仅用于历史 V2，构建和复验固定使用 `--rtl-profile v2` 与 `rtl-v2.sha256`。W4 双端输入检查和构建见 FRAME.md。

在 Linux、Python 3.11+、干净的集成提交上，指定允许使用的逻辑 CPU 和不存在的仓库外输出目录。输入为封存 CPU_LAB 和含六个启动文件的 IMAGES。先让同一物理核的 SMT 兄弟空闲，停止其他重负载。脚本设置亲和性并记录拓扑，无法排除其他任务抢占。

```sh
cd cpu-lab/native-sim
python3 tests/test_measure.py
python3 measure.py "$CPU_LAB" "$IMAGES" "$OUT" --cpu 4 --profile --small
```

* 只检查管线可加 `--pilot --cache true --variants o3 --phase requests`。每端各一次 detail 和 hot，不能用作速度裁决。失败保留已写文件，最终 report.json 仅在各步骤成功后写入，检查 pilot 字段。
* Rust 工具采用 locked release 与 target-cpu=native，接受 CARGO_TARGET_DIR。tools/output.log 记录 Cargo 详细调用。每档构建 V2 参数、显式 OPT_FAST=-Os、-O3 和 -O3 -flto，逐一检查生成模型实际编译命令中最后的优化级别。各 build 子目录保留 manifest、原始命令和 UNOPTFLAT 数。V2 沿用优化参数，双方统一开启断言、显式零初始化、单线程、关闭波形。可用 `--train DIR` 增加 GCC PGO，额外记录训练构建和工作负载。训练必须独立完成启动，四个实际装载文件不能与测量输入全同，训练程序的独立性还须人工核查。
* 默认 JIT 矩阵为全量或请求切片 × 逐字节或直接 RAM 访问。在实现对应开关的提交上用 `--techniques T01 T02 T03 T04 T06 T07 T09 --ablate`。依次为请求切片、sparse、bits、lazy、writeback、dedup、直接 RAM。矩阵包括全关、单项、全开、全开减一、指定交互组合。只在这些已测候选中选优。单项增益为全关时间除以单开时间，边际增益为选定组合移除该项的时间除以组合时间。另用四组同批数据报告联合增益除以两个单项增益之积，次序逐批反转。T03 依赖 T02，仅报告 T02 上的条件增益。独立 T03 和完整 T02×T03 不可识别，见 infeasible。sparse 双阶段共用入口的组合单列，不能归功于额外请求切片。
* 对每个候选先核对详测和冻结事件。热测只保留滚动摘要、设备终态、UART 和计数，逐次对齐详测。检查实际后端、JIT 边沿数、退出、程序哈希、模式与配置。摘要无法排除所有碰撞，进程自报后端需配合源码和独立运行审查。故障注入和首差重放另行验收。
* 各 CACHE 分开，先按正序和反序各一次完整 hot 预热、选优，取各端中位用时最短者，同值按标签排序。锁定后另跑 7 对，顺序 AB/BA 交替。每对比值为 Verilator hot_ns 除以 Syl hot_ns。按对有放回抽样 20000 次，种子 20261231，取中位数分布第 500 和 19500 个顺序统计量。任一端或比值的极差除以中位数超过 10%，或区间碰到 1、3、5、10 任一目标时加到 13 对。保留两次区间和不确定性标志。这是小样本描述性区间，未校正自适应加样或多重比较。达标须逐档检查最终下界、波动、完整证据和独立复验。
* primary 中的 hot_ns 从已装入初态到关机边沿，含四拍复位和在线设备、摘要，first_ns 到首个上升沿。process_ns 从创建子进程到退出，含加载、JIT 编译和输出。cold 从无缓存模型的源码开始，source_to_exit_ns 连续计入构建、测量脚本检查与完整进程，build_plus_process_ns 单独相加模型构建和运行进程时间。预装工具的编译、OS 页缓存刷新均不计，Syl 每个独立进程重新生成机器码。restart 是同进程首轮后从初态再跑一轮，取第二轮 hot_ns，进程时间含两轮。峰值 RSS 单位 KiB。可执行文件 text、整体体积与 JIT 代码字节数口径不同，分别列出。
* `--profile` 在主测外开启分阶段计时，采集设备、请求、应答、观测和边沿等累计耗时。perf 可用时额外对两端采集整进程硬件计数器，含启动与编译，见 perf 目录。process.json 记录调频、温度和限频等系统允许读取的字段，缺失表示不可用。计数和剖析时间不得进入主表。
* 首次正式结果完成后，以新目录运行 `python3 measure.py "$CPU_LAB" "$NEW_IMAGES" "$NEW_OUT" --cpu 4 --selection "$OUT/report.json" --holdout "$CHECKER"`。沿用原始二进制和参数，禁止重新选优。新输入保留六份文件名，并提供独立可信 Python 验收器，支持与 test_accept.py 相同的 check 子命令、detail 双端对齐和 JSON 退出证据。启动内容必须与调参、训练不同。留出集不再重复冷构建。
* `--small` 独立运行既有 12 设计两种长度的摘要校验，要求 104 条记录，输出 seeded.json。该组、CPU W2、Windows、其他主机和多轨迹均不并入 Linux 主表。

## 请求阶段的独立实验

在支持新计划的集成提交上，增加以下参数即可纳入选优。默认 S0 不增加候选。

```sh
python3 measure.py "$CPU_LAB" "$IMAGES" "$OUT" --cpu 4 --profile --ablate \
  --techniques T01 T02 T03 T04 T06 T07 T09 --schedules reuse pending
```

* 两个计划互斥。reuse 只在 T01 请求切片上复用，要求关闭 T02、T03。pending 必须在 T01 和 T02 上运行。每项各测依赖基线、基线加该项、其余可兼容项全部开启时的开关对照。将这些配置共同纳入调参。正式消融分别报告相对依赖基线的增益和从选定组合移除此项的边际增益，非法移除列入 infeasible。仍按独立 7 至 13 对计算。留出集只取已锁定的两个配置，复用原有 --selection 和 --holdout，不传 --schedules。单配置检查可用 --pilot --phase reuse 或 --pilot --phase pending，均配直接 RAM。
* 核对实际 request_plan，区分 full、static、sparse-shared、reuse 和 pending。reuse_hits 与 reuse_fallbacks 之和必须等于执行拍数，后者表示应答使请求求值失效，与引擎回退无关。pending 的分区计数只在 --profile 打开，依次记录分区数、请求分区数、索引读分区数、请求阶段执行次数、完整阶段执行次数和重复执行次数。主测禁用这六项计数。profile 还单独保留四类算术动态执行次数。未启用扩展的早期 S0 运行器可省略这些字段。

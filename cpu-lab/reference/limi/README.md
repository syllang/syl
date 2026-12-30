# RP · limi 双基线

源为 [limi edf477a](https://github.com/moinfra/limi/tree/edf477ab351a471cc0e5e1f3272b2551a2f4f9df)，Git 树 `a45dc481b9bb103147b828d2e679b8b2d3bae1a5`。P-RTL 读取提交内的 `soc/CoreNSCSCC.v`。P-Scala 从同一提交的 `hw/spinal` 重新生成独立的 Core 和 UART。工具先校验源码、原 RTL、初始化文件、构建描述与 GoldenModel 的内容摘要。两份 Core 分别按 RTL 的有效位寄存器逐项验证队列深度。

## 复现

从 Syl 根运行，需 Linux、curl、tar、Python 3.10+、Java 17、Icarus Verilog 和 vvp。实测 Python 3.14.7、GraalVM CE 17.0.8、Icarus 14.0 devel gc9ed76463。第一次运行下载源码和 Maven Central 的 18 个固定摘要 JAR。已有源码和缓存可离线重放。

```bash
set -eu
work=$(mktemp -d)
mkdir "$work/limi"
rev=edf477ab351a471cc0e5e1f3272b2551a2f4f9df
curl -fLsS "https://codeload.github.com/moinfra/limi/tar.gz/$rev" -o "$work/limi.tgz"
tar xzf "$work/limi.tgz" --strip-components=1 -C "$work/limi" \
    "limi-$rev/hw" "limi-$rev/soc" "limi-$rev/test" "limi-$rev/build.sbt" "limi-$rev/build.sc"
python3 -IB cpu-lab/tests/reference_p/run_test.py --limi "$work/limi" \
    --work "$work/run" --cache "$work/jars"
```

默认调用 P1 的独立 LA32R 解释器 `cpu-lab/tests/parallax/vm_test.py`。可通过 `--vm /path/to/vm_test.py` 指定同一接口的独立副本。运行目录含 `program.bin`、`rebuild/{hw,compile.log,generate.log,soc}`、`{rtl,scala}/{summary.json,trace.txt,replay.txt,uninitialized.txt}`。半途失败保留首个偏差的周期及实际输出。每次复验请用新目录。

仅重生成或将下游自备的 32 位字小端二进制装入两份核可用以下命令。自备镜像模式只采集提交和总线事件，差分由调用方负责。可加 `--profiles rtl` 或 `--profiles scala`。

```bash
python3 -IB cpu-lab/reference/limi/regenerate.py --limi "$work/limi" \
    --work "$work/fresh" --cache "$work/jars"
python3 -IB cpu-lab/tests/reference_p/run_test.py --limi "$work/limi" \
    --scala "$work/fresh/soc" --work "$work/custom" --image "$work/run/program.bin" --cycles 800
```

## 生成边界

原来的 `build.sbt` 引用相邻的 SpinalHDL 开发树。旧 Verilog 头部记载开发版 `49a99dae7b6ed938ae50042417514f24dcaeaaa8`。上游没有锁定可复建的本地目录。`build.sc` 使用 Scala 2.13.14，该版本拒绝源码中的 10 个仅含 implicit 参数列表的 case class。

本复现采用 `build.sbt` 的 Scala 2.12.18 及 `build.sc` 的 SpinalHDL 1.12.0，后者 Git 头为 `1aa7d7b5732f11cca2dd83bacc2a4cb92ca8e5c9`。用 `scala.tools.nsc.Main` 加 IDSL 插件编译、运行 `parallax.CoreNSCSCCGen`，保留顶层默认参数、同步 RAM 转换、非调试版乘法端口与 UART 生成。生成前只修改输出目录内的 Scala 副本，具体转换见 `regenerate.py:adapt`。

- 去掉两个未使用的测试导入。旧流水线 API 的阶段握手方法名用公开版的 `isFireing`。ROB 诊断字段和另一个 DCache 接口保持原名。
- 保留阶段锁检查。公开版 Lock 的计数为零当且仅当 isLoaded 为真。日志调用改用公开版签名，扁平化嵌套断言消息并转写不可打印的 null、整数和字符。
- 允许 MemAccessSize 的完整四分支覆盖 resultBE 默认值。未更改任何分支的数据、条件和选项。

## 仿真与结果

取指入口 `0x80000000`，取指组宽 4，单提交、ROB16、PRF64。上升沿前采样，8 个高电平同步复位沿后从拍 0 编号。名义 150 MHz，仿真周期 6666 ps。两片各 4 MiB 的异步读 SRAM 按字节写，未加载处保留 X，程序末加至多 64 个自跳转字作推测取指保护。UART 参数为 150 MHz 与 9600 baud，程序遇 UART 访问立即失败。仿真用 `-DSYNTHESIS` 排除上游条件调试块。乘法黑盒替换为有符号六级全精度模型。

四态仿真中未初始化的 ICache tag/LRU RAM 会反复填充。复现时仅预置这 64 行元数据为零，同时另跑 200 拍不预置的负例。原程序校验每次提交的 PC、架构目的寄存器、物理寄存器值与异常，验证所有队列指针取值、分支误预测下一拍冲刷、准确的六拍乘积、40 次存储及错路写抑制，重跑并逐事件匹配。把乘法结果事件移迟一拍会触发偏差。

| 3500 拍独立运行 | P-RTL | P-Scala |
|---|---|---|
| LQ/SQ | 8/8 | 32/16 |
| 首次提交 / 首次终止自跳 | 42 / 673 | 42 / 673 |
| 乘法读 / 写回 / 提交 | 44 / 50 / 52 | 44 / 50 / 52 |
| 冲刷 | 161、642、659 | 161、642、659 |
| 第 245 拍 LQ/SQ 分配指针 | 7/0 | 7/8 |
| 提交总数（含结尾自跳） | 953 | 953 |
| 不预置元数据的 200 拍提交 | 0 | 0 |

`COMMIT` 字段为周期、PC、rd、写值、ROB 指针、误预测、异常。无目的写时 rd 和写值置零。`STORE` 的地址、字节使能、数据逐有效沿记录，连续相同写电平合并为一次 SRAM 事务。`QUEUE` 记录变化时的两分配指针。各份摘要记录源、IP、镜像、VM、轨迹 SHA-256。这个程序的提交时刻相同，队列轨迹不同。

原始 `test/scala/GoldenModel.scala` 需外置 `../la32r-vm/target/debug/libla32r_vm_ffi.so`。固定源码未附该库或其版本，未跑原 FuzzyTest。这里的独立 VM 差分、行为乘法模型和仿真周期均不构成原厂 IP、板级时序或实板认证。

## 独立外部 LA32R 交叉检查

另外锁定 [LA32R-NEMU](https://gitee.com/wwt_panache/la32r-nemu/blob/993f212e0fda029c9b587fac47b5626cfe5cd9e4/README.md) 的 difftest 共享库，见[龙架构教学资料](https://loongsonlab.github.io/loongarch-learning/docs-la/others-la64-insn.html)。依赖 Git、GNU Make、GCC、flex 和 bison。对已生成的默认两份轨迹运行。

```bash
git init -q "$work/la-nemu"
git -C "$work/la-nemu" fetch --depth=1 https://gitee.com/wwt_panache/la32r-nemu.git \
    993f212e0fda029c9b587fac47b5626cfe5cd9e4
cpu-lab/tests/reference_p/nemu_test.sh "$work/la-nemu" "$work/run" "$work/cross"
```

脚本核对 Git 树，在独立归档里编译 `la32-reduced-ref_defconfig`，禁用教学工程的自动 Git 记录钩子。每个进程单独装载镜像，复位后将 NEMU 的 CPU 初始 PC 调整到核的 `0x80000000`。使用该版本导出的 CPU_state 读取真实 PC 和全部 32 个通用寄存器，执行一条指令再与退休后的完整寄存器镜像比较。实际 SRAM 整字写入顺序与 NEMU 存储队列比对。此检查针对默认无异常、无设备程序，与主测试的退出和事件覆盖检查配合使用。

原工程的 JNA 库是另一个接口。若要运行原测试，需提供与 limi 同级的 `la32r-vm` 源码、固定版本和构建方式，或可校验的 Linux 动态库 `../la32r-vm/target/debug/libla32r_vm_ffi.so` 及依赖。ABI 以 `test/scala/GoldenModel.scala` 的 La32rFfi 为准，包含 vm_create、vm_destroy、vm_load_binary、vm_step、vm_get_pc、vm_get_gpr、vm_get_all_gprs、vm_get_cycle_count、vm_read_memory、vm_get_status。FuzzyTest.scala 还引用同目录下的 LoongArch32R objdump 工具链。

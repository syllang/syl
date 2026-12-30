# RV · VexiiRiscv 上游复现

在 Syl 根目录运行。输出目录应为新路径且路径不含空格。首次构建从 GitHub 取三个固定提交，经 Maven Central 获取 JVM 依赖。也可设置 `VEXII_SOURCE` 为本地 Git 仓库的绝对路径，其中已初始化对应的两个子模块。生成器仅改动新克隆，去除不参与生成的 sbt repeat 与 assembly 插件并添加 `Reference.scala`。不需要发布包或编译上游整套回归。

```bash
set -e
work=$(mktemp -d)
ref="$PWD/cpu-lab/reference/vexii"
"$ref/generate.sh" "$work/build"
python3 -m pip install --target "$work/deps" unicorn==2.1.4
PYTHONPATH="$work/deps" python3 -B cpu-lab/tests/reference_v/test_reference.py "$work/build/out" --seed 12345
(cd "$work/build/out" && sha256sum -c "$ref/sha256sums")
```

实测工具为 Linux x86-64、Bash 5.3、Git 2.55、GraalVM CE Java 17.0.8、sbt 1.10.0、Scala 2.12.18、Clang 和 LLD 22.1.8、Python 3.14.7、Unicorn 2.1.4、Icarus Verilog 与 vvp 14.0 devel `gc9ed76463`。Clang 需带 RISC-V 后端。生成日志 `build/generate.log` 含每套完整参数名，`build/submodules.txt` 含依赖提交。每套产物保留在 `build/out/<配置>/`，含 Verilog、固件、ISA 参考事件 `oracle.txt`、仿真事件 `rtl.txt` 和接口波形 `reference.vcd`。

## 源与变更

- VexiiRiscv `ecbe1e1df2bf1a73fbdf2672d9efa640b84dca88`，SpinalHDL `d6adb711fdbb1bdb6c8a3db3ee3c836ac42cc40a`，rvls `2b978b8393fc363a3efabbf686f28b14a8abcbc3`。两个子模块由主仓库 Git 树锁定。rvls 仅编译绑定。
- `Reference.scala` 使用上游 `ParamSimple`、默认 PMA 和顶层 `VexiiRiscv`。每个配置都是单 hart、RV32IM_Zicsr_Zifencei、M 模式、无缓存、无 MMU、同步读寄存器堆。双发增加译码与执行通道，保留通道 0 的 LSU 和乘除法器。通道 1 支持整数运算、移位和分支。
- 原生 ADD4 的编码、两个操作数和四个独立字节加法器来自上游 `src/main/scala/vexiiriscv/execute/SimdAddPlugin.scala`。根据 `IntAluPlugin.layer.name` 找到唯一目标，在构建插件列表时安装。切换目标只改表中的层名，删除时用 `None`。不改译码、调度或写回模块。CFU 匹配整个 Custom0，和 ADD4 的编码重叠，故分别生成。

| 配置 | 通道数 | 扩展 | 实测退休数 | 同拍双写次数 |
|---|---:|---|---:|---:|
| single | 1 | 无，Custom0 非法 | 256 | 0 |
| dual | 2 | 无，Custom0 非法 | 256 | 37 |
| single_add4 | 1 | early0 | 364 | 0 |
| dual_add4_0 | 2 | early0 | 364 | 37 |
| dual_add4_1 | 2 | early1 | 364 | 37 |
| cfu | 1 | withCfu | 367 | 0 |
| cfu_disabled | 1 | 复用 cfu RTL，未写使能 CSR | 256 | 0 |

## 测试边界

时钟周期 10 ns，异步高复位于第八个下降沿释放，入口为 `0x80000000`。FetchCacheless 单发 32 位、双发 64 位，4 KiB ROM 以 NOP 填充空白。LsuCacheless 32 位，4 KiB RAM 从 `0x80001000` 开始，只接受对齐全字，先读后写。两口始终接受，下一拍按原 ID 返回，无错误。中断和时间输入清零。程序倒数第二条写入 `0x8000102c`，退休时结束。

Unicorn 逐条执行标准指令。Python 独立补足用例中的 Custom0、CFU 使能 CSR 和非法指令陷阱入口。陷阱路径核对处理程序读取的 mcause、mepc。使用上游 Whiteboxer 按年龄采样退休 PC、指令字及对应物理通道的 GPR 写回，另按握手顺序比较存储与 CFU 命令。只比较架构结果，周期数用于排错。ADD4 用例检查目标通道 16 次有效执行，并由临时 RTL 变异把字节加改成整字加，要求差分器抓到首次错误写回。

CFU 测试经 CSR `0xbc0` 选择设备 3、状态 2。设备每次接收时计数加一，返回两输入异或加上新计数。仅允许一笔在途，伪随机阻塞并延迟应答。检查未握手时的载荷稳定性、错路指令、使能前非法指令、命令序列与返回数据。种子 12345 实测 16 次接收、25 拍命令反压。这里未测多笔乱序响应、缓存、Linux 或全套 ISA 认证。

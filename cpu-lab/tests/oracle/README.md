# Q · 独立判分

在仓库根目录运行，Python 3.10+。第一条只用标准库。第二条另需同树
`cpu-lab/events`、`tests/rv32`、支持 riscv32 的 clang 与 lld，以及支持
loongarch32 的 llvm-mc。分支联测可用 `CPU_LAB` 指向含 events 的目录。

```sh
python3 -IB cpu-lab/tests/oracle/oracle_test.py
python3 -IB cpu-lab/tests/oracle/oracle_test.py --cross-check
```

公开样例从 PC 0 开始，寄存器全零。前两条设置 3 和 4，
第三条求乘积低字，第四条加 3。每条 PC 加 4。

```python
import sys
sys.path[:0] = ["cpu-lab", "cpu-lab/tests"]
from oracle import Machine, frames
import events

rv = [0x00300093, 0x00400113, 0x022081b3, 0x00118233]
la = [0x02800c01, 0x02801002, 0x001c0823, 0x00100464]
for isa, words in [("rv32", rv), ("la32r", la)]:
    cpu = Machine(isa, words)
    assert [cpu.step()["gpr"] for _ in words] == [[1,3],[2,4],[3,12],[4,15]]
    header = events.header(design=isa, image="public", seed=0, model="Q",
                           config={}, tool="python")
    events.write(isa + ".jsonl", header, frames(Machine(isa, words), 4))
```

## 架构

`Machine(isa, words, pc=0, regs=None, memory=None, add4=None, fx=False)`
从给定起始地址放置连续的 32 位指令。`regs` 映射寄存器编号到值，
`memory` 映射字节地址到字节，缺省为零。指令和数据空间分离，地址按
32 位回绕，按小端自然对齐访问。`step()` 返回 pc、insn、next_pc、
kind（retire 或 trap）、gpr（空或 [rd,value]）、trap（空或原因）和
store（空或 [byte_addr,mask,data]，最低位对应 byte_addr）。
陷阱记录保留出错 PC，随后停机。越出镜像或停机后再次步进抛出 StopIteration。
`frames(cpu, limit, hart=0)` 用测试事先冻结的步数生成 events/1 记录。
它不接受 DUT 给出的终止长度。记录内的 token 和周期只在模型内有意义。

- RV32 支持基础整数、乘除、FENCE、ECALL 和 EBREAK。
- LA32R 支持字整数算术逻辑、乘除、移位、字节至字的访存、条件分支、
  B、BL、JIRL、LU12I.W、PCADDU12I、BREAK 和 SYSCALL。除零超出本配置。
  编码由 LLVM 汇编交叉检查，未用外部 LA32R VM 核验。
- `add4=(mask,value)` 启用指定的字节独立加法。`fx=True` 启用公开的
  ADD4、无符号冻结除法、CFU0 和 CFU1。RV mask 为 fe00707f，
  编码依次为 0000000b、0000100b、0000200b、0200200b。
  LA mask 为 ffff8000，编码为 fc000000、fc008000、fc010000、fc018000。
  CFU 按架构顺序递增私有计数并返回两操作数加新计数，默认无局部复位。
- 未识别指令触发 illegal。本配置不模拟特权、异步中断、MMIO 和页表。
  RV 交叉检查使用旧示例的三组随机程序和旧顺序模型。新步进器不从
  旧模型、候选硬件、生产译码表或调度器加载语义。

## 事件与断言

从 `oracle` 导入以下类。输入均为边沿前的确定值，单比特用整数 0、1。
失败抛出 `Violation`，`code` 表示首个违规类别。每次实验必须调用
`finish()`，以检查未收响应、未排空或丢提交。外部无进度上限另由
events.compare 和驱动循环负责。

- `Bus(memory=None)` 调用 `request(client,txn,addr,mask=0,data=0)` 和
  `response(client,txn,data=None)`。读在接收请求时快照四字节，
  非零 mask 的写在接收请求时生效，必须应答。允许不同 (client,txn)
  任意顺序返回。同键未应答前禁止复用。
- `Dma(memory=None,channels=2,latency=1)` 使用
  `start(cycle,client,src,dst,words)`、`request(cycle,client,write,addr,data=0)`、
  `response(cycle,client,data=None)`、`done(cycle,client)`，只送实际握手。
  独立核对每个客户的源和目的、读回数据、最早响应时间和最终 ACK，
  允许任意仲裁顺序。最终内存见 `bus.memory`。
- `Monitor(mul_latency=1,ports=1,source=False)` 按因果次序调用
  `observe(cycle,event,token,**fields)`。token 为含代际的唯一字符串。
  accept 可带 slot、deps（生产者 token 列表）、wake、write 和 source。
  启用 source 检查时必须提供非空来源。issue 可带 mul=True 和 lhs、rhs。
  无停顿时乘法必须在指定拍 complete。complete 与 write 可带 data，
  write 可带 port。wake 必须在 complete 后，依赖者在 wake 后才可 issue。
  commit 按接受顺序检查必需的 wake、write。kill 立即释放槽，
  带 drain=True 时必须收到单独的 drain 事件，旧 token 不可再写。
- `Mul(latency)` 和 `Cfu()` 各自以 `sample(**signals)` 接收公开单元
  同名端口，去掉 clk 和 busy。每拍调用一次。乘法按实际推进沿计数，
  检查冻结、阻塞、撤销、清空、标签和乘积。每个 CFU 使用独立对象，
  检查 permit、命令保持、接受计数、同拍或延后响应与局部复位排空。
  输入 CountCfu 的 cmd_valid、out_valid、drained、count 都来自观测口。

公开反例涵盖错乘积、早完成、提前发射、写口冲突、缺来源、吞提交、
漏唤醒、错序、未知控制、过期返回、双重应答、数据错路和提前 done。
独立封存的附加题不随实现分发。模型自测、DUT 实测及外部参考核验分列。

## 共享单元黑盒复验

合入 X 和 FX 后可从仓库根执行以下命令。只通过四态交互协议交换公开端口。
若单元在独立工作树，可传 `--mul-lab` 和 `--fx-lab` 指向各自的 cpu-lab。
测试按固定种子加入随机阻塞、撤销、局部复位和迟到响应；每次实验要求
发生有效输出和完整排空，并输出编译器报告的源码摘要。

```sh
SYLC=sylc python3 -IB cpu-lab/tests/oracle/unit_test.py --seed 20261230
```

# V2b 单端口转换与缓存

以 `cpu-lab` 为包根，导入 `cores.mmu.mmu.Mmu`，可选 `cores.mmu.bus.MmuBus`。
在上升沿前采样。同步高有效复位与下游共享，清空所有状态，丢弃脏行。
发起方从拉高 valid 起，保持请求及权限上下文到 ready 上升沿。
中途重定向时由外层排空并丢弃应答，只有不可撤销的写入才能进入 MMU。

| op | 操作 |
|---|---|
| 0 | 取指 |
| 1 | 读 |
| 2 | 写 |
| 3 | 全局 SFENCE.VMA |
| 4 | 清空 I，逐行写回并失效 D，用于 FENCE.I 与 DMA 所有权转移 |
| 5 | 以写权限读，供外层串行 AMO |
| 6 | 仅检查写权限，供失败的 SC |
| 7 | 保留，返回访问错误 |

* 请求自然对齐，size 是字节数的 log2，读写数据均右对齐。误对齐异常由上游处理。RV32 的 va 与 satp 零扩展。priv 是经 MPRV 修正的有效特权级。M 模式或裸地址直接使用 va。
* Sv32 两级、Sv39 三级，检查虚拟地址、保留位、叶与非叶、超级页对齐、U/S、SUM、MXR。采用 Svade，A 或所需 D 为零时报告页故障。统一直接映射 8 项 TLB 以完整 satp 与 VPN 标识，每项 4 KiB。超级页拆为 4 KiB 项。软件修改页表后必须执行 SFENCE.VMA。
* check_pa 和 check_size 是物理检查地址与大小。ptw 指示 S 模式的页表读取。外部组合逻辑返回 deny 和 uncached。PMP 按实际指令或数据范围检查，允许缓存的 RAM 必须支持整行读取与写回。页表需要无副作用的普通 RAM。更改内存属性或交给外设前先完成 op=4。
* 分离物理 I/D 各 16 行，每行 8 字节。D 写分配，写回失败保留脏行。PTW 和 I 缺失可从 D 转发。自改代码必须执行 FENCE.I，执行后旧 I 行不可见。无多核探测，外部一致性代理可对整个共享区域设置 uncached。tlb_hit 在查询拍有效，cache_hit 只在无重填的命中完成拍有效。
* mem_valid 与 mem_ready 同拍完成一笔。mem_retry 要求重发且不得产生副作用，优先于 mem_error。mem_error 报告当前操作访问错误，包括写回失败。不可缓存访问直接传递原始大小和地址。可选 MmuBus 接 64 位地址和数据、8 位 ID 的 BusClient 或相同协议，单笔在途，写按字节选通。expand_read 必须由目标属性给出，仅允许无副作用的整字扩读。禁止时窄读就地报错。
* page_fault 与 access_fault 随 ready 返回，调用方按原操作产生 trap，使用原始虚拟地址作 tval。成功完成普通访存时 check_pa 可用于物理保留地址匹配。原子序列的互斥与保留由外层保证。

## 复验

从仓库根目录运行，SYLC 可指定编译器绝对路径。

```sh
cpu-lab/tests/mmu/test_mmu.sh
cpu-lab/tests/mmu/test_bus.sh
```

第一项使用 Verilator 与 C++17。独立模型逐次步行页表，直接更新架构字节存储。
测试比较 RTL 的异常、物理地址、读数据、等待期间的载荷与清理后的完整内存，
另测 TLB 保留旧映射、脏页表转发、指令失效、PMP 拒绝和写回失败后的恢复。
固定种子 0x5a320039。第二项使用 Icarus Verilog，将三个 Syl 生成模块接在一起，
独立阻塞 AW/W，检查窄访问、错误 ID 后恢复、脏行与事务数。单独复验时可用
BUS_ROOT 指向包含 interconnect 的 cpu-lab 目录。

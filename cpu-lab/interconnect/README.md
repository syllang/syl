# ID 总线与设备桥

从仓库根目录执行以下命令。需要 Python 3.10 以上、Syl 编译器及 Icarus Verilog。
指定新输出目录会保留每拍输入与采样、配置摘要、负例首错位置、生成的 RTL 与重放向量。

```sh
sylc --package-root cpu-lab cpu-lab/interconnect/board.syl --top BusBoard --out /tmp/board.sv
SYLC=sylc python3 -B cpu-lab/tests/bus/test_bus.py --out /tmp/bus --seed 20261230
```

## 接入

以 cpu-lab 为包根，导入 interconnect.axi.AxiId、interconnect.fabric.AxiPair、
interconnect.client.BusClient 或 interconnect.board.BusBoard。原 std.axi.Axi4 保持单隐式 ID。
BusBoard 在同一时钟域中连接两份 BusClient、一个 AxiPair 和一个 BoardTarget。
将 CPU 和 DMA 分别接到 a、b 的 cmd/rsp 口。cmd_addr 是对齐的字节地址，cmd_mask
最低位对应最低地址字节。请求和响应都在 valid 且 ready 时传输，等待期间保持载荷。
每次读或写各产生一次响应，读结果位于 rsp_data，写返回零。标签 rsp_id 回显 cmd_id。
rsp_err 报告总线错误或意外应答。LSU 将窄写数据与使能移至相应字节位置，窄读仅允许
对目标无害的整字扩读。在首次发送前完成权限与副作用检查，推测读被取消时仍须排空。

所有模块使用共同同步复位，传输前至少复位一个上升沿。复位丢弃所有未完成请求与应答，
同拍复位内存控制器及发起方。此前已完成的 RAM 写或串口传输不会回滚。活性要求主设备
最终提供承诺的全部数据并接收应答，下游最终接受请求并正确返回。共享返回寄存器或等待中
的外设会阻塞其他同路请求，无从设备响应时限。协议损坏由监视器报告，必须协同复位恢复。

## AXI4 子集

* A 为地址位数，W 为 32 或 64，I 为本地 ID 位数，S = W / 8，J = I + 1。
  AxiId 的顺序是 A、W、I、S，各 cell 参数以源码为准。每个端口有 AR/R、AW/W/B；
  可选旁带不在接口中，不支持 exclusive。LEN 为 8 位的拍数减一，SIZE 为 3 位字节数
  对数，BURST 为 2 位，RESP 为 2 位，WSTRB 为 S 位。W 无 ID。
* AxiPair 每主每方向最多受理两笔地址，额度到主端 RLAST 或 B 被接收才归还。
  读写分别轮转，每次发送整个事务。每个输入可预存一拍 W，地址仲裁锁定到下游接受
  AW 和最后一拍 W。目标 ID 的高位为主设备编号，低位为本地 ID。每个方向内保持
  同 ID 发送顺序，目标必须按该 ID 的发送顺序响应。不同 ID 的返回可以交错。
  仲裁器透明转发字段，由目标检查突发和译码。并发乱序测试接能延迟与重排的从设备。
* BoardTarget 是受限板级目标，每方向一笔在途，串行执行设备访问。仅 32 位对齐
  INCR 全宽传输，1 至 256 拍。窄访问、非对齐、跨 4 KiB、其他突发类型返回
  SLVERR (2)，未映射返回 DECERR (3)。错误读保留全部拍数，非法写按 LEN 排空。
  写突发累计错误，RAM 错误不保证整个突发原子性。发送方必须正确设置 LAST。
* 两块独立 4 MiB SRAM 位于 0x80000000 和 0x80400000。ram_valid 且 ram_ready
  当拍完成访问，ram_bank 选块，ram_word 为块内字索引，ram_mask 为低位优先字节使能。
  外部宏控制器需在读结果有效时再给 ready，ram_err 时禁止提交该拍写入。
* UART 窗口为 0xbfd00000 起 1 KiB，仅支持单拍。偏移 0 读 RX 字节、写 TX 字节，
  分别等待 rx_valid、tx_ready。仅 lane 0 生效，高位随整字写忽略，仅选高位时报错，
  全零写无效果。偏移 4 只读状态，位 0 是 TX 就绪，位 1 是 RX 有效。其余窗口内
  偏移返回 SLVERR。设备寄存器只在握手时传输一次，应答阻塞不会再次触发。

## 可替换命令桥

三者都只有一笔在途，使用相同的 cmd/rsp。仅支持自然对齐整字传输和字节写使能。
原子、权限与一致性由上层完成。接口不传输探测、独占或原子信号。

| cell | 物理接口 | 应答和限制 |
|---|---|---|
| BusClient | AXI4 显式 ID，单拍 INCR | AW/W 独立，R/B 必须晚于对应请求握手。非零状态、错 ID 或 R 无 LAST 报错 |
| WishboneClient | B4 Classic，ADR 是零扩展字地址，SEL 对应字节 | CYC/STB 保持到 ACK 或 ERR，无 RTY 和流水扩展 |
| TileLinkClient | TL-UL 单拍 Get、PutFullData、PutPartialData，source 为 cmd_id | 可在 A 握手拍接收 D。检查 source、size、opcode、param、denied 和 corrupt，不用 sink |

测试覆盖三桥 A=W=32/64 且 I=5、双主 A=W=32 I=8 与 A=W=64 I=2。
非法参数通过 sylc sim 触发 compile_error。基线编译器单独运行 check 或 emit 时可
将该错误留给生成的 RTL，在生产构建前需用相同参数执行仿真配置检查。
test_monitor.py 从各端口握手队列检查路由、数据、顺序、额度和保持条件。负例在同一
合法跟踪上逐个改变一拍并重放前缀。violations.json 的拍号从并发阶段的第 0 拍起算，
对应 trace.jsonl 中 cycle 减 5。逐拍对照从首个复位边沿之后开始，含再次复位。

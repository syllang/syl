# P0 乱序实验核

在仓库根目录使用 Python 3.10+、Icarus 和 sylc，输出路径须未创建。

```sh
SYLC=/path/to/sylc python3 -IB cpu-lab/tests/ooo/run_test.py --latency 3 --rf 0 --out /tmp/p0
```

默认使用 manual/bindings/p0.syl。用 --root 指向含 bindings 的候选目录。
测试复用 tools/matrix/sim.py 驱动原生 cpu-ref，逐拍重放到 Icarus，
用 tests/oracle 及 events 独立核对退休、首个错误和排空。
输出含指令流、逐拍引脚、生成 RTL、测试台、架构事件和覆盖计数。
延迟可选 1、3、6，RF 可选 0（组合读取）或 1（带保持的同步读取）。

宿主接受连续两条标有字节 PC 的 LA32R 真指令。输入端按顺序消费
valid && ready 的前缀。第二条受阻时从端口 0 重新提交。
支持 ADD.W、ADDI.W、MUL.W、B、BL。绑定内的 p_extension 决定乘法与扩展的译码。默认实验编码 ADD4、FreezeDiv、
CountCfu 0/1（掩码 ffff8000，基值 fc000000、fc008000、fc010000、
fc018000）。不支持的编码和被移除的功能返回背压。
分支默认预测顺序流。分支退休后的下一拍丢弃未接纳的输入并重定向，
从再下一拍起接收目标地址指令。同步高复位。全部输出取上升沿前的值。

4 个 ROB 槽各带 IQ 有效位。32 位连续票号低两位寻址，写回需全票号匹配。
复位时所有映射指向恒零 p0。40 个 PRF 字中 p1 到 p39 可分配，数组高位
补零以满足 6 位索引范围。单端口优先级由 P0Execute 负责。完成时可以
同拍前递，退休按序至多两条，分支截断其右侧退休。撤销清空所有可撤销
执行单元，CFU 等到 ROB 头才进入，局部复位请求在该设备有在途操作时锁存至写回后执行。
实验核不含访存、异常和取指。宿主推进需要解除外部设备阻塞并恢复 advance。

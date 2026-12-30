# V2 单核 Linux 启动与持续运行

`SystemCore` 运行真实 RV64IMA_Zicsr_Zifencei、Sv39、M/S/U 单核配置。
关闭 F/D、C、扩展门铃、双发射和前端私有缓存。分别启用与禁用 MMU 的物理 I/D 缓存。
两次均经过 V1、特权单元、PMP、原子端口和 MMU。Verilator 侧仅实现物理 RAM、
定时器、UART、关机寄存器及记录功能。QEMU virt 单独运行同一组镜像。

## 复现

从仓库根执行。使用 GNU/Linux 小端主机、Bash、curl、xz、GNU make、bc、
flex、bison、ELF 头文件、标准主机编译工具、Python 3。
镜像锁使用 LLVM 官方 Linux x86_64 22.1.8 发行包
（clang 与 lld 对应 `ca7933e47d3a3451d81e72ac174dcb5aa28b59d1`），
包括 llvm-objcopy 等工具。内核构建使用自带的 dtc 和 gen_init_cpio。
保留约 2 GiB 工作空间。参考环境为 QEMU 11.2.0、Verilator 5.053
（v5.052-85-g270c528af）、sylc 0.1.0。将 sylc 放入 PATH 或设置 SYLC 为绝对路径。

```bash
work=$(mktemp -d)
soc="$PWD/cpu-lab/soc/linux"
tests="$PWD/cpu-lab/tests/linux"
(cd "$work" && "$soc/build.sh")
python3 -IB "$tests/test_boot.py" "$work" "$work/reference"
for cache in true false; do
    CACHE=$cache "$tests/test_rtl.sh" "$work/build-$cache"
    python3 -IB "$tests/test_boot.py" "$work" "$work/run-$cache" \
        --syl "$work/build-$cache/rtl/obj_dir/VSystemCore"
done
python3 -B "$tests/test_evidence.py" "$work/reference" "$work/run-true" "$work/run-false"
```

构建会下载并校验 Linux 6.6.30。离线时把同名源码压缩包放入新工作目录。
内核无源码补丁，tinyconfig 后固定配置和时间，重新构建固件和根文件系统可在同一
工作目录运行 `build.sh --payload-only`。构建和运行分别校验 `SHA256SUMS`。
运行目录必须全新。每个 RTL 默认限制十亿周期，可用 `--cycles` 缩短失败复现。
QEMU 参考用 icount，RTL 以 100 MHz CPU 对 10 MHz 时基运行。

## 固定地址与软件边界

|物理地址|功能|
|---|---|
|0x80000000|64 MiB DRAM 起始、M 模式复位、前 2 MiB 固件保留|
|0x80200000|S 模式 Linux Image|
|0x81e00000|固件传递给内核的设备树|
|0x82000000|外部 newc initramfs，含 /dev/console 和静态 /init|
|0x02004000、0x0200bff8|单 hart mtimecmp、mtime|
|0x10000000、0x10000005|UART 发送、线路状态|
|0x00100000|32 位关机寄存器，成功值 0x5555|

固件按本配置实现旧 SBI 的 set_timer、console_putchar 和 shutdown，
将机器定时器中断转给 S 模式。Linux 6.6.30 启动时会探测非对齐访问速度。
固件用 MPRV 在原权限下按字节完成普通整数读写，要求代码可读、
操作数在已映射 RAM 内。嵌套故障、非对齐 MMIO 和非对齐原子操作不在支持范围。
固件配置了全地址范围 PMP 和计数器访问，仅面向本单核验证环境。

## 判据与证据

PID 1 检查自身进程号，重复八轮更新 8192 个 32 位字，每轮执行一次
nanosleep 并写出结果，最后调用 reboot(POWER_OFF)。Python 独立计算每轮预期值。
以真实关机写和进程返回码判定完成，不能单靠串口标记通过。

每次输出 `status.json`、`serial.log`、`events.log`、`stderr.log`。
RTL 另存最后 128 次退休的 `recent.log`。事件包括陷阱、物理设备访问、
各权限首个退休、每百万退休采样和结束统计。检查器要求三种权限、Sv39
用户调用、取指及数据页故障、两级定时器中断、非对齐处理和成功关机。
跨环境比较完整串口字节和 19 个 U 模式系统调用 PC。中断次数及内部时序随
实现变化。负例测试篡改轮次、U 退休、系统调用、定时器和关机记录。

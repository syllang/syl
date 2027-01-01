/* Single-hart RV64, legacy SBI. Reserve 2 MiB below the kernel via FDT. */
.section .text
.global _start
_start:
    li t0, 0x80010000
    csrw mscratch, t0
    la t0, trap
    csrw mtvec, t0
    li t0, -1
    csrw pmpaddr0, t0
    li t0, 31
    csrw pmpcfg0, t0
    li t0, 7
    csrw mcounteren, t0
    li t0, 0xb1af
    csrw medeleg, t0
    li t0, 0x222
    csrw mideleg, t0
    csrw satp, zero
    li t0, 0x880
    csrw mstatus, t0
    li t0, 0x80200000
    csrw mepc, t0
    li a0, 0
    li a1, 0x81e00000
    mret

.balign 4
trap:
    csrrw sp, mscratch, sp
    sd t0, -8(sp)
    sd t1, -16(sp)
    csrr t0, mcause
    bltz t0, timer
    li t1, 4
    beq t0, t1, misaligned
    li t1, 6
    beq t0, t1, misaligned
    li t1, 9
    bne t0, t1, fault
    csrr t0, mepc
    addi t0, t0, 4
    csrw mepc, t0
    beqz a7, set_timer
    li t0, 1
    beq a7, t0, putchar
    li t0, 8
    beq a7, t0, shutdown
    li a0, -1
    j done
putchar:
    li t0, 0x10000000
1:  lbu t1, 5(t0)
    andi t1, t1, 32
    beqz t1, 1b
    sb a0, 0(t0)
    j success
set_timer:
    li t0, 0x02004000
    sd a0, 0(t0)
    li t0, 32
    csrc mip, t0
    li t0, 128
    csrs mie, t0
success:
    li a0, 0
    j done
timer:
    slli t0, t0, 1
    li t1, 14
    bne t0, t1, fault
    li t0, 128
    csrc mie, t0
    li t0, 32
    csrs mip, t0
done:
    ld t0, -8(sp)
    ld t1, -16(sp)
    csrrw sp, mscratch, sp
    mret
fault:
    li t0, 0x13333
    j finish
shutdown:
    li t0, 0x5555
finish:
    li t1, 0x100000
    sw t0, 0(t1)
    j finish

/* Linux 6.6 probes unaligned access early. Emulate ordinary integer
 * loads/stores via byte accesses at the trapped privilege (MPRV). The
 * instruction is 32-bit and readable in this no-C, readable-text profile.
 * Nested faults, MMIO and atomics are outside this firmware's contract. */
misaligned:
    addi sp, sp, -272
    sd zero, 0(sp)
    .irp n,1,3,4,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        sd x\n, (8*\n)(sp)
    .endr
    csrr t1, mscratch
    sd t1, 16(sp)
    ld t1, 264(sp)
    sd t1, 40(sp)
    ld t1, 256(sp)
    sd t1, 48(sp)
    csrr a0, mepc
    csrr a1, mtval
    li a2, 0x20000
    csrs mstatus, a2
    lwu a3, 0(a0)
    csrc mstatus, a2
    andi a4, a3, 127
    srli a5, a3, 12
    andi a5, a5, 7
    andi t1, a5, 3
    beqz t1, fault
    li t2, 1
    sll t2, t2, t1
    li t1, 3
    beq a4, t1, load_bytes
    li t1, 35
    bne a4, t1, fault
    srli t1, a3, 20
    andi t1, t1, 31
    slli t1, t1, 3
    add t1, sp, t1
    ld t3, 0(t1)
    csrs mstatus, a2
1:  sb t3, 0(a1)
    srli t3, t3, 8
    addi a1, a1, 1
    addi t2, t2, -1
    bnez t2, 1b
    csrc mstatus, a2
    j resume
load_bytes:
    add a1, a1, t2
    li t3, 0
    csrs mstatus, a2
2:  addi a1, a1, -1
    lbu t4, 0(a1)
    slli t3, t3, 8
    or t3, t3, t4
    addi t2, t2, -1
    bnez t2, 2b
    csrc mstatus, a2
    li t1, 2
    bne a5, t1, 3f
    sext.w t3, t3
3:  li t1, 1
    bne a5, t1, 4f
    slli t3, t3, 48
    srai t3, t3, 48
4:  srli t1, a3, 7
    andi t1, t1, 31
    slli t1, t1, 3
    add t1, sp, t1
    sd t3, 0(t1)
resume:
    addi a0, a0, 4
    csrw mepc, a0
    ld t1, 16(sp)
    csrw mscratch, t1
    .irp n,1,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        ld x\n, (8*\n)(sp)
    .endr
    addi sp, sp, 272
    csrrw sp, mscratch, sp
    mret

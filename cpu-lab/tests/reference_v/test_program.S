    .option norvc
    .text
    .globl _start
_start:
    lui s0, 0x80001
    la a0, trap
    csrw mtvec, a0
    li t0, 0xff80ffff
    li t1, 0x01010101
    li t2, 17
    li t3, 0x80000000
    li t4, -1
    div a1, t3, t4
    remu a2, t0, zero
    divu a3, t1, zero
    sw a1, 0(s0)
    sw a2, 4(s0)
    sw a3, 8(s0)
    lw a4, 4(s0)
    add a5, a4, t1
    sw a5, 12(s0)
    li s1, 16
integer:
    mul a0, t0, t2
    xor a1, t1, t0
    srai a2, t1, 5
    mulh a3, t0, t1
    add t0, a0, a2
    div a4, t0, t2
    add t1, a1, a3
    rem a5, t1, t2
    sw a3, 16(s0)
    sw t0, 20(s0)
    sw a4, 24(s0)
    sw a5, 28(s0)
    addi s1, s1, -1
    bnez s1, integer
#ifdef CFU
    li a6, 0x80020003
    csrw 0xbc0, a6
#endif
    li t0, 0xff80ffff
    li t1, 0x01010101
    li s1, 16
custom:
    beq t0, t0, correct
    .insn r 0x0b, 0, 0, a1, t1, t1
correct:
    .insn r 0x0b, 0, 0, a0, t0, t1
    sw a0, 32(s0)
    add t0, a0, t2
    xor t1, t1, t0
    addi s1, s1, -1
    bnez s1, custom
    j done
trap:
    csrr a0, mcause
    csrr a1, mepc
    sw a0, 36(s0)
    sw a1, 40(s0)
done:
    sw zero, 44(s0)
    j .

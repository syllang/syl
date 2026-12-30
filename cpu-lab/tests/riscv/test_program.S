.text
.global _start
_start:
#ifdef ENABLE_C
    c.li a0, 1
    c.li a1, 2
    c.addi a0, 1
    c.addi a0, 2
    c.nop
#endif
    .option push
    .option norvc
    auipc sp, 4
    andi sp, sp, -16
    li a2, 6
    li t1, 0
1:  addi a0, a0, 3
    xori a1, a1, -7
    addi a2, a2, -1
    add t1, a0, a1
    bne a2, zero, 1b
    jal ra, 2f
    sw zero, 0(sp)
2:  auipc t0, 0
    addi t0, t0, 16
    jalr ra, 1(t0)
    sw zero, 0(sp)
    lui t1, 0xffff8
    addi t1, t1, -129
    sb t1, 1(sp)
    sh t1, 2(sp)
    sw t1, 4(sp)
    lb t2, 1(sp)
    lbu t3, 1(sp)
    lh t4, 2(sp)
    lhu t5, 2(sp)
    lw t6, 4(sp)
#if __riscv_xlen == 64
    sd t1, 8(sp)
    ld t2, 8(sp)
    lwu t3, 4(sp)
    slli t4, t1, 47
    srli t5, t1, 44
    srai t6, t1, 48
    slliw a0, t1, 3
    srliw a1, t1, 12
    sraiw a2, t1, 7
    addiw a3, t1, 8
#endif
    # Exercise both outcomes of every conditional branch. A taken
    # branch must also prevent the wrong-path store from reaching RAM.
    li t0, -1
    li t1, 1
    .macro outcomes op, lhs, rhs, other
      \op \lhs, \rhs, 11f
      sw zero, 0(sp)
11:   \op \lhs, \other, 12f
      addi t2, t2, 1
12:
    .endm
    outcomes beq,  t0, t0, t1
    outcomes bne,  t0, t1, t0
    outcomes blt,  t0, t1, t0
    outcomes bge,  t0, t0, t1
    outcomes bltu, t1, t0, t1
    outcomes bgeu, t1, t1, t0
    fence rw, rw
    fence.i
    .option pop
#ifdef ENABLE_C
    .balign 4
    c.addi16sp sp, -32
    c.addi4spn a0, sp, 64
    c.lui a2, 7
    c.li a3, -1
    c.sw a3, 36(a0)
    c.lw a4, 36(a0)
    c.swsp a4, 4(sp)
    c.lwsp a5, 4(sp)
    c.mv s0, a3
    c.slli s0, 10
    c.srai s0, 4
    c.srli a5, 3
    c.andi a5, 15
    c.xor a5, a4
    c.or a5, a3
    c.and a5, a3
    c.sub a5, a3
    c.add s0, a3
    c.beqz a5, 5f
    c.swsp a2, 4(sp)
5:  c.bnez a3, 6f
    c.swsp a2, 4(sp)
6:  c.j 7f
    c.swsp a2, 4(sp)
7:
#if __riscv_xlen == 64
    c.addiw a5, -2
    c.subw a5, a3
    c.addw a5, a4
    c.sd a5, 72(a0)
    c.ld a4, 72(a0)
    c.sdsp a4, 8(sp)
    c.ldsp a3, 8(sp)
#else
    c.jal 8f
    c.swsp a2, 4(sp)
8:
#endif
    la t0, 9f
    c.jalr t0
    c.swsp a2, 4(sp)
9:  la t0, 10f
    c.jr t0
    c.swsp a2, 4(sp)
10: c.addi16sp sp, 32
#endif
#ifdef ENABLE_ADD4
    li a0, -1
    li a1, 0x1ff0403
    .insn r 0xb, 0, 0, a2, a0, a1
    add a3, a2, a1
#endif

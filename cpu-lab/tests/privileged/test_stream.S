/* Bare-metal RV64 program, single hart. Never read reset GPRs except x0. */
.option norvc
.option norelax
.section .text
.global _start
_start:
    la t0, machine
    csrw mtvec, t0
    la t0, supervisor
    csrw stvec, t0
    /* Read-only NA4 exception, followed by a full NAPOT grant. */
    la s0, readonly
    srli t0, s0, 2
    csrw pmpaddr0, t0
    li t0, -1
    csrw pmpaddr1, t0
    li t0, 0x1f11
    csrw pmpcfg0, t0
    li t0, 0x108
    csrw medeleg, t0
    li t0, 2
    csrw mideleg, t0
    csrw mie, t0
    li t0, 0x132
    csrw mscratch, t0
    csrrsi t1, mscratch, 9
    csrrci t2, mscratch, 17
    csrrwi t3, mscratch, 13
    csrrw t4, mscratch, zero
    csrrs t5, mscratch, t1
    csrrc t6, mscratch, t2
    csrr s7, mscratch
    /* Suppressed writes, illegal read-only write, ECALL at M. */
    csrr t2, mhartid
    csrw mhartid, t2
    ecall
    la t1, atomic_word
    li t2, -5
    sd t2, 0(t1)
    li t2, 3
    amoadd.d a0, t2, (t1)
    amomax.w a1, t2, (t1)
    amomin.w a2, t2, (t1)
    amoswap.d a3, t2, (t1)
    amoor.d a4, t2, (t1)
    amoxor.w a5, t2, (t1)
    amoand.d a6, t2, (t1)
    amominu.w a7, t2, (t1)
    amomaxu.d s1, t2, (t1)
    lr.d s2, (t1)
    sc.d s3, t2, (t1)
    sc.d s4, t2, (t1)
    ld s5, 0(t1)
#ifdef FP
    li t0, 0x2000
    csrs mstatus, t0
    li t0, 5
    fcvt.d.w f4, t0
    fsd f4, 0(t1)
    fld f2, 0(t1)
    fadd.d f1, f2, f4
    fcvt.w.d a3, f1
    fcvt.s.w f3, zero
    fdiv.s f5, f3, f3
    csrr a2, fflags
#endif
    fence.i
    li t0, 0x800
    csrw mstatus, t0
    la t0, start_s
    csrw mepc, t0
    mret
start_s:
    sfence.vma
    lw a0, 0(s0)
    sw zero, 0(s0)
    lw a1, 0(s0)
    csrr a3, mstatus
    ebreak
    ecall
    csrsi sstatus, 2
    csrsi sip, 2
    csrr s2, sip
    la t0, start_u
    csrw sepc, t0
    csrw sstatus, zero
    sret
start_u:
    csrr t2, sstatus
    sfence.vma
    ecall
    lw a3, 0(s0)
    li t0, 0x100000
    li t1, 0x5555
    sw t1, 0(t0)
    j .
machine:
    csrr s8, mcause
    csrr s9, mepc
    addi s9, s9, 4
    csrw mepc, s9
    mret
supervisor:
    csrr s10, scause
    bltz s10, software
    csrr s11, sepc
    addi s11, s11, 4
    csrw sepc, s11
    sret
software:
    csrci sip, 2
    sret
.balign 64
readonly: .word 0xabbafcca
.balign 64
atomic_word: .dword 0

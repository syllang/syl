.text
.globl _start
_start:
    .option norvc
    la t1, handler
    csrw mtvec, t1
    fmv.w.x f0, zero            // FS off
    li t0, 0x2000
    csrs mstatus, t0
    li s0, 1024
    li t0, 1
    fcvt.s.w f0, t0
    li t0, 3
    fcvt.s.w f1, t0
    fdiv.s f2, f0, f1, rtz
    fmv.x.w a0, f2
    fsrmi 3
    fdiv.s f3, f0, f1, dyn
    fmv.x.w a0, f3
    fmv.w.x f4, zero
    fdiv.s f5, f0, f4
    fdiv.s f6, f4, f4
    frcsr a0
    fsflagsi 0
    frcsr a0
    fsrmi 7
    fadd.s f0, f1, f1, dyn      // reserved dynamic rounding
    fsrmi 0
    flw f0, 2(s0)               // misaligned
    flw f0, 32(s0)              // data fault
    fmv.x.w a0, f0              // all three traps preserved f0
    fsw f3, 0(s0)
    flw f7, 0(s0)
    fmv.x.w a0, f7
#if __riscv_flen == 64
    fcvt.d.s f8, f1
    fmadd.d f9, f8, f8, f8
    .option rvc
    c.fsd f9, 8(s0)
    c.fld f10, 8(s0)
    .option norvc
    fmv.x.d a0, f10
    fsqrt.d f11, f10
    fcvt.w.d a0, f11, rtz
#elif __riscv_xlen == 32
    fmv.s f8, f1
    .option rvc
    c.fsw f8, 8(s0)
    c.flw f9, 8(s0)
    .option norvc
    fcvt.w.s a0, f9, rtz
#endif
    li a0, 777
    j .
handler:
    csrr t1, mepc
    addi t1, t1, 4
    csrw mepc, t1
    mret

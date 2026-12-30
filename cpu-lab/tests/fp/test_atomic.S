.text
.globl _start
_start:
    li t0, 0x2000
    csrs mstatus, t0
    la s0, slot
    li t0, 1
    fcvt.d.w f0, t0
    fadd.d f1, f0, f0
    fsd f0, (s0)
    lr.d.aq a0, (s0)
    fsd f1, (s0)             // invalidate the reservation
    sc.d.rl a0, zero, (s0)
    li t1, 1
    slli t1, t1, 63
    amoxor.d.aqrl a0, t1, (s0)
    fld f2, (s0)             // read the new sign bit through the D-cache
    fcvt.w.d a0, f2
    fcvt.s.d f3, f0
    fsw f3, 4(s0)
    addiw t1, zero, 1
    slli t1, t1, 31
    addi t2, s0, 4
    amoxor.w a0, t1, (t2)
    flw f4, 4(s0)
    fcvt.w.s a0, f4
    fence.i                  // write back the dirty line before completion
    li a0, 777
    j .
.balign 128
slot:
    .dword 0

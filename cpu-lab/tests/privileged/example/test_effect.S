/* Send messages to a machine CSR. Inspect policy rows for each write
 * and event rows for the previous contents and rejected accesses. */
.option norvc
.option norelax
.section .text
.global _start
_start:
    csrrwi a0, 0x7c1, 5
    csrrsi a1, 0x7c1, 2
    csrrci a2, 0x7c1, 1
    csrr a3, 0x7c1
    csrrci a4, 0x7c1, 0

    /* A nonzero register index holding zero still requests a write. */
    li t0, 0
    csrrs a5, 0x7c1, t0
    csrw 0x7c1, zero
    csrr a6, 0x7c1
    csrwi 0x7c1, 9

    la t0, unknown
    csrw mtvec, t0
    csrwi 0x7c2, 1
    j .
unknown:
    /* Permit instruction fetch in U, then try to send from U. */
    la t0, denied
    csrw mtvec, t0
    li t0, -1
    csrw pmpaddr0, t0
    csrwi pmpcfg0, 31
    la t0, user
    csrw mepc, t0
    csrw mstatus, zero
    mret
user:
    csrwi 0x7c1, 3
    j .
denied:
    csrr a7, 0x7c1
    li t0, 0x100000
    li t1, 0x5555
    sw t1, 0(t0)
    j .

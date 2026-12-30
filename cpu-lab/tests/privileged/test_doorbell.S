/* A software-visible side effect crossing CSR, retirement and MMU.
 * Two 1 GiB mappings initially alias physical DRAM. Change one page
 * table entry after filling its TLB entry, then command invalidation. */
.option norvc
.option norelax
.section .text
.global _start
_start:
    la t0, handler
    csrw mtvec, t0
    li t0, -1
    csrw pmpaddr0, t0
    li t0, 31
    csrw pmpcfg0, t0
    li s0, 0x80004000
    li t0, 0x200000cf
    sd t0, 0(s0)
    sd t0, 16(s0)
    li t0, 0x80005000
    li t1, 0x1234
    sd t1, 0(t0)
    li t0, 0x8000000000080004
    csrw satp, t0
    csrwi 0x7c0, 1
    li t0, 0x800
    csrw mstatus, t0
    la t0, supervisor
    csrw mepc, t0
    mret
supervisor:
    sfence.vma
#ifdef POLICY
    li s1, 0x6000
    ld a5, 0(s1)
    li s1, 0x7000
    ld a6, 0(s1)
#endif
    li s1, 0x5000
    ld a0, 0(s1)
    sd zero, 0(s0)
    csrr a1, 0x5c0
    ld a2, 0(s1)
    csrwi 0x5c0, 1
#ifdef POLICY
    csrwi 0x5c0, 2
#endif
    csrr a3, 0x5c0
    ld a4, 0(s1)
    ecall
handler:
    csrr s2, mcause
    csrr s3, mtval
#ifdef POLICY
    li t0, 0x5000
    beq s3, t0, finish
    csrr t0, mepc
    addi t0, t0, 4
    csrw mepc, t0
    mret
finish:
#endif
    li t0, 0x100000
    li t1, 0x5555
    sw t1, 0(t0)
    j .

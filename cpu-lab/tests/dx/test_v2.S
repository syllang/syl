.section .text
.option norvc
.option norelax
.global _start
_start:
  la t0, trap
  csrw mtvec, t0
  li t0, -1
  csrw pmpaddr0, t0
  csrwi pmpcfg0, 31
  li t0, 0x80004000
  li t1, 0x200000cf
  sd t1, 16(t0)
  sd t1, 0(t0)
  li t1, 0x321
  sd t1, 0x700(t0)
  li t1, 0x8000000000080004
  csrw satp, t1
  li t1, 0x800
  csrw mstatus, t1
  la t1, supervisor
  csrw mepc, t1
  mret
supervisor:
  sfence.vma
  li t2, 0x4700
  ld a0, 0(t2)
  sd zero, 0(t0)
  sfence.vma
  ld a1, 0(t2)
  ecall
trap:
  csrr a2, mcause
  csrr a3, mtval
  li t6, 0x6ab
  li t0, 0x100000
  li t1, 0x5555
  sw t1, 0(t0)
  j .

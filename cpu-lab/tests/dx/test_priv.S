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
  csrwi mscratch, 3
  csrrwi a0, mscratch, 7
  csrrsi a1, mscratch, 8
  csrrci a2, mscratch, 1
  la t0, user
  csrw mepc, t0
  csrw mstatus, zero
  mret
user:
  csrrwi a3, mscratch, 9
  ecall
trap:
  csrr a4, mcause
  csrr a5, mscratch
  li t6, 0x6ab
  li t0, 0x100000
  li t1, 0x5555
  sw t1, 0(t0)
  j .

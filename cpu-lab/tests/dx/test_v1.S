.section .text
.global _start
_start:
  .option rvc
  c.li a0, 6
  .option norvc
  addi a1, zero, 10
1:
  addi a1, a1, 3
  addi a0, a0, -1
  bne a0, zero, 1b
  beq a0, zero, 2f
  addi a1, a1, -1
2:
  addi t6, zero, 0x6ab
  ebreak

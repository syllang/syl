#ifndef SYL_RV32_SOC_H
#define SYL_RV32_SOC_H

// The startup code stores the return value from main here. Zero means success.
#define HOST_EXIT 0x10000010

#ifndef __ASSEMBLER__
#include <stdint.h>

// Aligned MMIO accesses. A write to TX waits for the previous frame.
#define UART_TX (*(volatile uint8_t *)0x10000000u)
#define UART_READY (*(volatile const uint32_t *)0x10000004u)
#define GPIO (*(volatile uint8_t *)0x10000008u)
#define CYCLES (*(volatile const uint32_t *)0x1000000cu)
#endif
#endif

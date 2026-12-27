#include "soc.h"

// Deliberately keep the operands in .data and scratch space in .bss.
// A second boot must restore both even though SRAM survives reset.
static volatile uint32_t seed = 37;
static volatile uint32_t modulus = 65521;
static volatile uint32_t samples[16];
static volatile union {
    uint32_t word;
    uint16_t half[2];
    uint8_t byte[4];
} lanes;

static void print_result(uint32_t result) {
    const char *message = "Syl RV32IM ";
    while (*message) {
        UART_TX = *message++;
    }
    for (int shift = 28; shift >= 0; shift -= 4) {
        UART_TX = "0123456789abcdef"[(result >> shift) & 15];
    }
    UART_TX = '\n';
    while (!UART_READY) {
    }
}

int main(void) {
    uint32_t start = CYCLES;
    if (seed != 37 || modulus != 65521 || lanes.word != 0) {
        return 1;
    }
    lanes.word = 0x11223344;
    lanes.byte[1] = 0x55;
    lanes.half[1] = 0xa5f0;
    if (lanes.word != 0xa5f05544 || lanes.byte[3] != 0xa5 || lanes.half[0] != 0x5544) {
        return 2;
    }

    // Generate a deterministic sequence and verify a weighted checksum
    // after reading it back from RAM. All products fit in 32 bits.
    uint32_t state = seed;
    for (unsigned i = 0; i < 16; ++i) {
        if (samples[i] != 0) {
            return 3;
        }
        state = (state * 48271u) % modulus;
        samples[i] = state;
    }
    seed = state;
    uint32_t total = 0;
    for (unsigned i = 0; i < 16; ++i) {
        total += (i + 1) * samples[i];
    }
    GPIO = (uint8_t)total;
    print_result(total);
    if (total != 0x00587354 || -(int32_t)total / (int32_t)modulus != -88) {
        return 4;
    }
    if (GPIO != 0x54 || CYCLES - start < 16) {
        return 5;
    }
    return 0;
}

#include "soc.h"

int main(void) {
    GPIO = 0xa1;
    // ROM is readable but cannot be written. Younger stores must be squashed.
    *(volatile uint32_t *)0x800 = 0xbadc0deu;
    GPIO = 0xff;
    return 0;
}

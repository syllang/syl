#include "soc.h"

int main(void) {
    // Startup will try a second exit store after main returns. Its trap
    // must override this provisional success on the external status pins.
    GPIO = 0xc3;
    *(volatile uint32_t *)HOST_EXIT = 0;
    return 0;
}

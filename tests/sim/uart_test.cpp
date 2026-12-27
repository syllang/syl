#include "common/sim_harness.hpp"
#include "VUartTx.h"

int main() {
    VUartTx dut;
    dut.start = 0;
    dut.data = 0;
    sim::apply_sync_reset(dut);
    SIM_CHECK(dut.ready && dut.tx, "idle after reset");

    const unsigned clocks = TEST_CLOCKS_PER_BIT;
    dut.start = 1;
    // Leave start asserted and change data on every busy cycle. The DUT
    // must sample once and complete the entire stop bit before accepting.
    for (unsigned byte = 0; byte < 256; ++byte) {
        SIM_CHECK(dut.ready, "ready before each byte");
        dut.data = byte;
        for (unsigned i = 0; i < 10 * clocks; ++i) {
            sim::tick(dut, dut.clk);
            const unsigned bit = i / clocks;
            const unsigned frame = (1u << 9) | (byte << 1);
            SIM_CHECK_EQ(dut.tx, (frame >> bit) & 1u, "8N1 bit value and width");
            SIM_CHECK(!dut.ready, "no acceptance inside the frame");
            dut.data ^= 0xff;
        }
        sim::tick(dut, dut.clk);
        SIM_CHECK(dut.tx && dut.ready, "idle after stop");
    }

    // Abort a frame with a nonzero divider phase. The next start must get
    // a full bit time even when it follows reset immediately.
    dut.data = 0;
    for (unsigned i = 0; i < clocks + 2; ++i) sim::tick(dut, dut.clk);
    dut.rst = 1;
    sim::tick(dut, dut.clk);
    SIM_CHECK(dut.tx && !dut.ready, "reset aborts and blocks acceptance");
    dut.rst = 0;
    dut.data = 0xff;
    for (unsigned i = 0; i < clocks; ++i) {
        sim::tick(dut, dut.clk);
        SIM_CHECK(!dut.tx, "full start after reset");
    }
    sim::tick(dut, dut.clk);
    SIM_CHECK(dut.tx, "first bit after reset");
    dut.final();
}

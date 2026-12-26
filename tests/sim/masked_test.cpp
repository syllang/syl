#include "common/sim_harness.hpp"
#include "VByteMaskedRam.h"
#include <array>
#include <random>

int main() {
    VByteMaskedRam dut;
    std::array<uint32_t, 16> words{};
    uint32_t previous = 0;
    auto step = [&](unsigned wa, unsigned ra, uint32_t data, unsigned mask, bool we, bool re) {
        dut.we = we;
        dut.re = re;
        dut.waddr = wa;
        dut.raddr = ra;
        dut.wdata = data;
        dut.wmask = mask;
        if (re) previous = words[ra];
        if (we) {
            for (unsigned i = 0; i < 4; ++i) {
                if (!(mask & (1 << i))) continue;
                const uint32_t lane = 0xffu << (8 * i);
                words[wa] = (words[wa] & ~lane) | (data & lane);
            }
        }
        sim::tick(dut, dut.clk);
        SIM_CHECK_EQ(dut.rdata, previous, "byte enables and synchronous read-before-write");
    };
    // Prime all locations and the read register before checking the model.
    dut.we = dut.re = 1;
    dut.waddr = dut.raddr = dut.wdata = 0;
    dut.wmask = 15;
    sim::tick(dut, dut.clk);
    std::mt19937 rng(147);
    for (unsigned i = 0; i < 16; ++i) step(i, 0, rng(), 15, true, true);
    for (unsigned mask = 0; mask < 16; ++mask) {
        step(3, 3, ~words[3], mask, true, true);
        step(3, 3, 0, 15, false, true);
    }
    for (unsigned i = 0; i < 4096; ++i)
        step(rng() % 16, rng() % 16, rng(), rng() % 16, rng() & 1, rng() & 1);
    dut.final();
}

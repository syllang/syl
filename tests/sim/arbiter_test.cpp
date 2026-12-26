#include "common/sim_harness.hpp"
#include <random>

#ifdef TEST_FIXED
#include "VPriorityArbiter.h"
int main() {
    VPriorityArbiter dut;
    for (int req = 0; req < 128; ++req) {
        dut.req = req;
        dut.eval();
        SIM_CHECK_EQ(dut.grant, req & -req, "lowest requested bit");
    }
    dut.final();
}
#else
#include "VRoundRobinArbiter.h"
int main() {
    VRoundRobinArbiter dut;
    constexpr unsigned n = 5;
    unsigned ptr = 0, held = 0, stalls = 0, accepted = 0;
    unsigned pending = 0;
    dut.req = dut.ready = 0;
    sim::apply_sync_reset(dut);
    auto step = [&](unsigned arrivals, bool ready) {
        pending |= arrivals;
        dut.req = pending;
        dut.ready = ready;
        dut.eval();
        unsigned winner = held;
        for (unsigned i = 0; i < n && !winner; ++i)
            winner = pending & (1u << ((ptr + i) % n));
        SIM_CHECK_EQ(dut.grant_valid, winner != 0, "valid follows requests");
        SIM_CHECK_EQ(dut.grant, winner, "one-hot winner remains locked through stalls");
        if (winner && ready) {
            pending &= ~winner;
            for (unsigned i = 0; i < n; ++i)
                if (winner == (1u << i)) ptr = (i + 1) % n;
            ++accepted;
        }
        held = ready ? 0 : winner;
        if (held) ++stalls;
        sim::tick(dut, dut.clk);
    };
    step(16, false);
    for (unsigned i = 0; i < 32; ++i) step(15, false);
    step(0, true);
    for (unsigned i = 0; i < 50; ++i) step(31, true);
    for (unsigned i = 0; i < 8; ++i) step(0, true);
    std::mt19937 rng(0x771);
    for (unsigned i = 0; i < 5000; ++i) step(rng() & 31, rng() % 3 == 0);
    SIM_CHECK(stalls > 3000 && accepted > 1400, "contention and progress");
    dut.final();
}
#endif

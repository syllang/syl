#include "common/sim_harness.hpp"
#include <deque>
#include <random>

#ifdef TEST_STREAM
#include "VStreamAsyncFifo.h"
using Dut = VStreamAsyncFifo;
#else
#include "VAsyncFifo.h"
using Dut = VAsyncFifo;
#endif

// Drive opposite clock ratios and coincident edges. Only pre-edge handshakes
// affect the queue, so a write can never bypass a simultaneous read.
void exercise(unsigned whalf, unsigned rhalf) {
    Dut dut;
    dut.wclk = dut.rclk = 0;
    std::deque<uint32_t> queue;
    std::mt19937 rng(0xacf0 + whalf);
    unsigned sent = 0, received = 0, blocked = 0, held = 0;
    constexpr unsigned words = 40000;
    bool offering = false;
    for (unsigned t = 1; t < 4000000; ++t) {
        const bool reset = t <= 128;
        dut.wrst = dut.rrst = reset;
        const bool write_edge = t % whalf == 0 && !dut.wclk;
        const bool read_edge = t % rhalf == 0 && !dut.rclk;
        if (write_edge && !offering && !reset && sent < words)
            offering = (rng() & 7) != 0;
        const bool ready = t > 1024 && (sent == words || (rng() & 3) != 0);
        const uint32_t data = (sent + 1) * 0x9e3779b9u;
#ifdef TEST_STREAM
        dut.up_valid = offering;
        dut.up_payload = data;
        dut.down_ready = ready;
        dut.eval();
        const bool writable = dut.up_ready;
        const bool valid = dut.down_valid;
        const uint32_t front = dut.down_payload;
        if (reset) SIM_CHECK(!writable && !valid, "reset blocks both streams");
#else
        dut.push = offering;
        dut.wdata = data;
        dut.pop = ready;
        dut.eval();
        const bool writable = !dut.full;
        const bool valid = !dut.empty;
        const uint32_t front = dut.rdata;
#endif
        if (!reset) {
            if (valid) {
                SIM_CHECK(!queue.empty(), "no phantom read");
                SIM_CHECK_EQ(front, queue.front(), "stable prefetched head and FIFO order");
            }
            if (t == 1024) {
                SIM_CHECK_EQ(queue.size(), 8u, "exact usable capacity");
                SIM_CHECK(!writable, "full stops writes");
            }
            if (write_edge && offering) {
                if (writable) {
                    SIM_CHECK(queue.size() < 8, "no overwrite even at coincident edges");
                    queue.push_back(data);
                    ++sent;
                    offering = false;
                } else {
                    ++blocked;
                }
            }
            if (read_edge && valid) {
                if (ready) {
                    queue.pop_front();
                    ++received;
                } else {
                    ++held;
                }
            }
            if (received == words && !valid && writable) break;
        }
        if (t % whalf == 0) dut.wclk ^= 1;
        if (t % rhalf == 0) dut.rclk ^= 1;
        dut.eval();
        ++sim::cycle;
    }
    SIM_CHECK_EQ(received, words, "drained all writes without timeout");
    SIM_CHECK(queue.empty() && blocked && held, "full and stalled read coverage");
    dut.final();
}

int main() {
    exercise(3, 7);
    exercise(11, 3);
}

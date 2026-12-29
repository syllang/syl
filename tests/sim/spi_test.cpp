#include "common/sim_harness.hpp"
#include "VSpiController.h"
#include <array>

int main() {
    constexpr bool cpol = TEST_MODE & 2, cpha = TEST_MODE & 1;
    constexpr unsigned half = TEST_HALF_PERIOD;
    VSpiController dut;
    dut.req_valid = dut.rsp_ready = dut.miso = 0;
    sim::apply_sync_reset(dut);
    SIM_CHECK(dut.req_ready && dut.cs_n && dut.sck == cpol, "idle after reset");

    // Model a peripheral at the wire boundary. Shift MISO on setup edges
    // and reconstruct the master's byte from MOSI on sample edges.
    bool selected = false;
    auto exchange = [&](unsigned tx, unsigned reply, bool last, unsigned stalls) {
        SIM_CHECK(dut.req_ready && !dut.rsp_valid, "available for request");
        SIM_CHECK_EQ(!dut.cs_n, selected, "CS across bytes");
        dut.tx_data = tx;
        dut.last = last;
        dut.req_valid = 1;
        dut.rsp_ready = !stalls;
        sim::tick(dut, dut.clk);
        dut.req_valid = 0;
        dut.tx_data ^= 255;
        dut.last = !last;
        dut.miso = cpha ? 0 : reply >> 7;
        SIM_CHECK(!dut.cs_n && dut.sck == cpol, "CS setup");
        unsigned sent = 0, bits = 0;
        for (unsigned edge = 0; edge < 16; ++edge) {
            const bool leading = !(edge & 1);
            const bool sample = leading != cpha;
            const bool sck = dut.sck, mosi = dut.mosi;
            for (unsigned i = 1; i < half; ++i) {
                sim::tick(dut, dut.clk);
                SIM_CHECK_EQ(dut.sck, sck, "SCK half-period");
                SIM_CHECK_EQ(dut.mosi, mosi, "MOSI between edges");
                SIM_CHECK(!dut.cs_n && !dut.req_ready && !dut.rsp_valid, "busy");
            }
            sim::tick(dut, dut.clk);
            SIM_CHECK_EQ(dut.sck, cpol ^ leading, "SCK polarity");
            SIM_CHECK(!dut.cs_n && !dut.req_ready && !dut.rsp_valid, "selected for 16 edges");
            if (sample) {
                SIM_CHECK_EQ(dut.mosi, mosi, "stable MOSI on sample edge");
                sent = (sent << 1) | mosi;
                ++bits;
            } else if (bits < 8) {
                dut.miso = (reply >> (7 - bits)) & 1;
            }
        }
        SIM_CHECK_EQ(sent, tx, "MSB-first MOSI byte");

        for (unsigned i = 0; i < half; ++i) {
            SIM_CHECK(!dut.cs_n && !dut.rsp_valid, "CS hold after trailing edge");
            sim::tick(dut, dut.clk);
        }
        selected = !last;
        for (unsigned i = 0; i <= stalls; ++i) {
            SIM_CHECK(dut.rsp_valid && !dut.req_ready, "held response");
            SIM_CHECK_EQ(dut.rx_data, reply, "MSB-first MISO byte");
            SIM_CHECK_EQ(dut.cs_n, last, "deselect only on last");
            SIM_CHECK_EQ(dut.sck, cpol, "no clock while stalled");
            dut.rsp_ready = i == stalls;
            dut.miso ^= 1;
            sim::tick(dut, dut.clk);
        }
        SIM_CHECK(!dut.rsp_valid, "single response");
        if (last) {
            for (unsigned i = stalls + 1; i < half; ++i) {
                SIM_CHECK(dut.cs_n && !dut.req_ready, "CS high between transactions");
                sim::tick(dut, dut.clk);
            }
        }
        SIM_CHECK(dut.req_ready, "accept after hold and response");
        return sent;
    };

    // Write a register and read it back in a second two-byte transaction.
    std::array<unsigned, 128> registers{};
    const auto addr = exchange(0x12, 0, false, 3);
    registers[addr] = exchange(0xa6, 0, true, 0);
    const auto read = exchange(0x92, 0, false, 0);
    exchange(0, registers[read & 127], true, 12);
    for (unsigned i = 0; i < 256; ++i) {
        exchange(i, (i * 73 + 41) & 255, (i % 7 == 6) || i == 255, i % 11);
    }

    // Abort an active byte, then a stalled response under continuous CS.
    for (unsigned elapsed : {5 * half, 17 * half}) {
        dut.tx_data = 0xf0;
        dut.last = 0;
        dut.req_valid = 1;
        dut.rsp_ready = 0;
        sim::tick(dut, dut.clk);
        dut.req_valid = 0;
        for (unsigned i = 0; i < elapsed; ++i) sim::tick(dut, dut.clk);
        SIM_CHECK(!dut.cs_n, "abort while selected");
        SIM_CHECK_EQ(dut.rsp_valid, elapsed == 17 * half, "abort phase");
        dut.rst = 1;
        dut.eval();
        SIM_CHECK(!dut.req_ready && !dut.rsp_valid, "no transfers in reset");
        sim::apply_sync_reset(dut);
        SIM_CHECK(dut.cs_n && dut.sck == cpol && !dut.rsp_valid, "reset releases SPI");
        exchange(0x37, 0x61, true, 0);
    }
    dut.final();
}

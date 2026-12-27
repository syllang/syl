#include "common/sim_harness.hpp"
#include "VSerialLogger.h"
#include <array>
#include <deque>

int main() {
    VSerialLogger dut;
    dut.bus_req_valid = dut.bus_rsp_ready = dut.dma_valid = 0;
    sim::apply_sync_reset(dut);
    std::array<uint16_t, 16> history{};
    std::deque<uint16_t> packets;
    unsigned count[2] = {};
    unsigned accepted = 0, frames = 0, stalls = 0;
    // Distinct tags and bytes distinguish a reordered packet from a bad UART bit.
    auto packet = [&](unsigned lane) {
        return uint16_t(((0x80 * lane + count[lane]) << 8) |
                        ((count[lane] * 53 + lane * 99) & 255));
    };
    unsigned remaining = 0, byte = 0;
    for (unsigned n = 0; n < 1600; ++n) {
        dut.dma_valid = accepted < 96 ? 3 : 0;
        dut.dma_payload = (uint32_t(packet(1)) << 16) | packet(0);
        dut.eval();
        const unsigned lane = accepted % 2;
        const bool push = dut.dma_valid && dut.dma_ready;
        SIM_CHECK_EQ(dut.dma_ready, dut.dma_valid && packets.size() < 6 ? 1u << lane : 0,
                     "round robin and six-packet FIFO");
        if (dut.dma_valid && !push) ++stalls;
        if (!remaining && !packets.empty()) {
            history[frames % 16] = packets.front();
            byte = packets.front() & 255;
            packets.pop_front();
            ++frames;
            remaining = 10;
        } else if (remaining) {
            --remaining;
        }
        if (push) {
            packets.push_back(packet(lane));
            ++count[lane];
            ++accepted;
        }
        sim::tick(dut, dut.clk);
        const unsigned bit = remaining == 10 ? 0 : remaining <= 1 ? 1 : (byte >> (9 - remaining)) & 1;
        SIM_CHECK_EQ(dut.tx, bit, "8N1 frame");
        SIM_CHECK_EQ(dut.log_index, frames % 16, "circular log");
    }
    SIM_CHECK(frames == 96 && packets.empty() && stalls > 500, "backpressure and drain");

    auto access = [&](unsigned addr, bool write, unsigned mask, uint16_t data) {
        dut.bus_addr = addr;
        dut.bus_write = write;
        dut.bus_wstrb = mask;
        dut.bus_wdata = data;
        dut.bus_req_valid = 1;
        dut.bus_rsp_ready = 0;
        dut.eval();
        SIM_CHECK(dut.bus_req_ready, "request accepted");
        sim::tick(dut, dut.clk);
        dut.bus_req_valid = 0;
        for (unsigned i = 0; i < 3; ++i) {
            SIM_CHECK(dut.bus_rsp_valid && !dut.bus_req_ready && !dut.bus_err, "held response");
            if (!write) SIM_CHECK_EQ(dut.bus_rdata, history[addr], "packet tag and data");
            sim::tick(dut, dut.clk);
        }
        dut.bus_rsp_ready = 1;
        sim::tick(dut, dut.clk);
    };
    for (unsigned addr = 0; addr < 16; ++addr) access(addr, false, 0, 0);
    access(4, true, 2, 0xabcd);
    history[4] = (history[4] & 255) | 0xab00;
    access(4, false, 0, 0);
    dut.final();
}

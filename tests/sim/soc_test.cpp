#include "common/sim_harness.hpp"
#include "VSerialLogger.h"
#include <array>
#include <deque>

using Log = std::array<uint16_t, 16>;

static void transmit(VSerialLogger& dut, Log& history, bool collisions) {
    dut.bus_req_valid = dut.bus_rsp_ready = dut.dma_valid = 0;
    sim::apply_sync_reset(dut);
    std::deque<uint16_t> packets;
    unsigned count[2] = {};
    unsigned accepted = 0, frames = 0, stalls = 0;
    // Distinct tags and bytes distinguish a reordered packet from a bad UART bit.
    auto packet = [&](unsigned lane) {
        return uint16_t(((0x80 * lane + 0x40 * collisions + count[lane]) << 8) |
                        ((count[lane] * 53 + lane * 99 + 17 * collisions) & 255));
    };
    unsigned remaining = 0, byte = 0;
    unsigned pending = 0, writes = 0, reads = 0;
    uint16_t response = 0;
    for (unsigned n = 0; n < 1600; ++n) {
        dut.dma_valid = (count[0] < 48) | ((count[1] < 48) << 1);
        dut.dma_payload = (uint32_t(packet(1)) << 16) | packet(0);
        // On even frames let a masked host write win the RAM port. On odd
        // frames read that same word on the exact edge the UART overwrites it.
        const bool can_launch = !remaining && !packets.empty();
        const bool request = collisions && can_launch && !pending;
        const bool write = request && !(frames & 1);
        const unsigned addr = (frames + write) % history.size();
        dut.bus_req_valid = request;
        dut.bus_write = write;
        dut.bus_addr = addr;
        dut.bus_wstrb = 1 + (frames / 2) % 3;
        dut.bus_wdata = 0xa57c ^ (frames * 0x101);
        dut.bus_rsp_ready = pending == 1;
        dut.eval();
        SIM_CHECK_EQ(dut.bus_req_ready, !pending, "no new request during response");
        SIM_CHECK_EQ(dut.bus_rsp_valid, pending != 0, "response valid");
        SIM_CHECK(!dut.bus_err, "host request error");
        if (pending) {
            SIM_CHECK_EQ(dut.bus_rdata, response, "held response despite RAM changes");
            --pending;
        } else if (request) {
            pending = 3;
            if (write) {
                const uint16_t mask = (dut.bus_wstrb & 1 ? 0x00ff : 0) |
                                      (dut.bus_wstrb & 2 ? 0xff00 : 0);
                history[addr] = (history[addr] & ~mask) | (dut.bus_wdata & mask);
                response = 0;
                ++writes;
            } else {
                response = history[addr];
                ++reads;
            }
        }

        const unsigned lane = accepted % 2;
        const bool push = dut.dma_valid && dut.dma_ready;
        SIM_CHECK_EQ(dut.dma_ready, dut.dma_valid && packets.size() < 6 ? 1u << lane : 0,
                     "round robin and six-packet FIFO");
        if (dut.dma_valid && !push) ++stalls;
        if (can_launch && !write) {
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

    if (collisions) {
        SIM_CHECK_EQ(writes, 48u, "host write delayed a ready frame");
        SIM_CHECK_EQ(reads, 48u, "read old word while logging a frame");
    }
}

int main() {
    VSerialLogger dut;
    Log history{};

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
    for (bool collisions : {false, true}) {
        transmit(dut, history, collisions);
        for (unsigned addr = 0; addr < history.size(); ++addr) access(addr, false, 0, 0);
    }
    access(4, true, 2, 0xabcd);
    history[4] = (history[4] & 255) | 0xab00;
    access(4, false, 0, 0);
    // Exercise every 16-bit readback, including independent byte patterns.
    for (unsigned word = 0; word <= 0xffff; ++word) {
        const unsigned addr = word % history.size();
        access(addr, true, 3, word);
        history[addr] = word;
        access(addr, false, 0, 0);
    }
    dut.final();
}

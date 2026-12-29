#include "../sim/common/sim_harness.hpp"
#include "VRv32Bus.h"
#include <array>
#include <fstream>

namespace {
constexpr uint32_t uart = 0x10000000, ready = uart + 4, gpio = uart + 8;
constexpr uint32_t ticks = uart + 12, status = uart + 16, ram = 0x1000;

void reset(VRv32Bus& dut) {
    dut.rst = 1;
    dut.eval();
    SIM_CHECK(!dut.i_ready && !dut.d_ready, "no requests accepted in reset");
    sim::apply_sync_reset(dut);
    SIM_CHECK(!dut.i_ready && dut.tx && !dut.gpio && !dut.exit_valid && !dut.exit_code,
              "reset clears pending fetch, UART, GPIO and exit");
}

// One wait cycle for ROM and RAM reads. All requests here except UART
// transfers complete without any further backpressure.
uint32_t access(VRv32Bus& dut, uint32_t addr, unsigned mask = 0,
                uint32_t value = 0, bool fault = false) {
    dut.d_valid = 1;
    dut.d_addr = addr;
    dut.d_wstrb = mask;
    dut.d_wdata = value;
    dut.eval();
    if (addr < 2 * ram && !mask) {
        SIM_CHECK(!dut.d_ready && !dut.d_fault, "synchronous read waits one cycle");
        sim::tick(dut, dut.clk);
    }
    SIM_CHECK(dut.d_ready, "expected data handshake");
    SIM_CHECK_EQ(dut.d_fault, fault, "access permission");
    const uint32_t result = dut.d_rdata;
    if (fault || mask) SIM_CHECK_EQ(result, 0u, "no read data for writes or faults");
    sim::tick(dut, dut.clk);
    dut.d_valid = 0;
    return result;
}

void check_rom(VRv32Bus& dut) {
    std::ifstream image("firmware.hex");
    std::array<uint32_t, 1024> rom{};
    for (auto& word : rom) SIM_CHECK(image >> std::hex >> word, "complete boot image");
    SIM_CHECK(rom[0] && rom[0] != rom[1], "distinct reset instructions");
    access(dut, 0, 15, ~rom[0], true);
    access(dut, 0xfff, 8, 0xff000000, true);

    // Read every word on both ports, deliberately at different addresses.
    dut.i_valid = dut.d_valid = 1;
    dut.d_wstrb = 0;
    for (unsigned i = 0; i < rom.size(); ++i) {
        const unsigned j = (31 * i + 17) % rom.size();
        dut.i_addr = i * 4;
        dut.d_addr = j * 4 + (i % 4);
        dut.eval();
        SIM_CHECK(!dut.i_ready && !dut.d_ready, "simultaneous read issue");
        sim::tick(dut, dut.clk);
        SIM_CHECK(dut.i_ready && dut.d_ready && !dut.i_fault && !dut.d_fault,
                  "simultaneous read response");
        SIM_CHECK_EQ(dut.i_rdata, rom[i], "instruction fetch");
        SIM_CHECK_EQ(dut.d_rdata, rom[j], "data read of aligned ROM word");
        sim::tick(dut, dut.clk);
    }
    dut.d_valid = 0;
    for (uint32_t addr : {1u, 2u, ram, uart, 0x80000000u, 0xfffffffcu}) {
        dut.i_addr = addr;
        sim::tick(dut, dut.clk);
        SIM_CHECK(dut.i_ready && dut.i_fault && !dut.i_rdata, "invalid fetch");
        sim::tick(dut, dut.clk);
    }
    dut.i_valid = 0;
}

void check_ram(VRv32Bus& dut) {
    for (unsigned i = 0; i < 1024; ++i) {
        access(dut, ram + 4 * i, 15, 0x58100000u + i);
    }
    for (unsigned i = 0; i < 1024; ++i) {
        SIM_CHECK_EQ(access(dut, ram + 4 * i), 0x58100000u + i, "RAM address decode");
    }
    uint32_t word = 0x581003ff;
    for (unsigned mask = 1; mask < 16; ++mask) {
        const uint32_t data = mask * 0xfedcba9u;
        access(dut, 0x1ffc, mask, data);
        for (unsigned lane = 0; lane < 4; ++lane) {
            const uint32_t bits = 255u << (lane * 8);
            if (mask & (1u << lane)) word = (word & ~bits) | (data & bits);
        }
        SIM_CHECK_EQ(access(dut, 0x1ffc + mask % 4), word, "byte enables");
    }
    // Cancel pending reads, then attempt a write while reset is held.
    dut.i_valid = dut.d_valid = 1;
    dut.i_addr = 0;
    sim::tick(dut, dut.clk);
    SIM_CHECK(dut.i_ready && dut.d_ready, "both reads in flight");
    dut.d_wstrb = 15;
    dut.d_wdata = ~word;
    reset(dut);
    dut.i_valid = dut.d_valid = 0;
    SIM_CHECK_EQ(access(dut, 0x1ffc), word, "reset preserves SRAM and suppresses writes");
}

void check_mmio(VRv32Bus& dut) {
    reset(dut);
    for (unsigned i = 0; i < 32; ++i) SIM_CHECK_EQ(access(dut, ticks), i, "cycle counter");
    SIM_CHECK_EQ(access(dut, ready), 1u, "UART initially ready");
    for (uint32_t addr : {0x2000u, uart, uart + 1, gpio + 1, status, status + 4,
                          0x10001008u, 0x80000008u, 0xfffffffcu}) {
        access(dut, addr, 0, 0, true);
    }
    for (uint32_t addr : {0x2000u, ready, ticks, gpio + 1, status + 4, 0x10001008u}) {
        access(dut, addr, 15, 0xcafe, true);
    }
    for (unsigned mask = 1; mask < 15; ++mask) {
        access(dut, status, mask, 0x1234, true);
        if (mask != 1) {
            access(dut, uart, mask, 0xf0, true);
            access(dut, gpio, mask, 0x55, true);
        }
    }
    SIM_CHECK(!dut.gpio && dut.tx && !dut.exit_valid, "failed writes have no side effects");
    access(dut, gpio, 1, 0xa5);
    SIM_CHECK_EQ(dut.gpio, 0xa5u, "GPIO byte");
    access(dut, gpio, 15, 0x12345678);
    SIM_CHECK_EQ(access(dut, gpio), 0x78u, "GPIO word");
    access(dut, status, 15, 0x13572468);
    access(dut, status, 15, 0, true);
    SIM_CHECK(dut.exit_valid && dut.exit_code == 0x13572468, "first exit preserved");
    access(dut, uart, 1, 0x55);
    SIM_CHECK(!dut.tx, "start bit");
    access(dut, uart, 2, 0x5500, true); // invalid access cannot stall behind TX
    SIM_CHECK_EQ(access(dut, ready), 0u, "UART busy");
    reset(dut);
    SIM_CHECK_EQ(access(dut, ready), 1u, "reset aborts UART frame");
}

void check_uart(VRv32Bus& dut) {
    constexpr unsigned frame = 10 * TEST_CLKS_PER_BIT + 1; // one idle clock after stop
    constexpr std::array<uint8_t, 6> bytes{0, 255, 0x55, 0x80, 0x31, 0x96};
    unsigned offered = 0;
    for (unsigned n = 0; n < frame * bytes.size(); ++n) {
        dut.d_valid = offered < bytes.size();
        dut.d_addr = uart;
        dut.d_wstrb = offered % 2 ? 1 : 15;
        dut.d_wdata = dut.d_valid ? bytes[offered] : 0;
        dut.eval();
        if (dut.d_valid) {
            SIM_CHECK_EQ(dut.d_ready, n % frame == 0, "back-to-back frame acceptance");
            SIM_CHECK(!dut.d_fault, "TX never faults while backpressured");
            if (dut.d_ready) ++offered;
        }
        sim::tick(dut, dut.clk);
        const unsigned bit = (n % frame) / TEST_CLKS_PER_BIT;
        const unsigned pin = bit == 0 ? 0 : bit >= 9 ? 1 : (bytes[n / frame] >> (bit - 1)) & 1;
        SIM_CHECK_EQ(dut.tx, pin, "each 8N1 clock");
    }
    SIM_CHECK_EQ(offered, bytes.size(), "accepted exactly one write per frame");
    SIM_CHECK_EQ(access(dut, ready), 1u, "UART drained");
    SIM_CHECK(dut.tx, "idle high");
}
}

int main() {
    VRv32Bus dut;
    dut.i_valid = dut.d_valid = dut.d_wstrb = 0;
    dut.i_addr = dut.d_addr = dut.d_wdata = 0;
    reset(dut);
    check_rom(dut);
    check_ram(dut);
    check_mmio(dut);
    check_uart(dut);
    dut.final();
    std::cout << "PASS Rv32Bus " << sim::cycle << " clocks\n";
}

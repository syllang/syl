#include "../sim/common/sim_harness.hpp"
#include "VRv32Soc.h"
#include <string>

namespace {
constexpr unsigned baud_divisor = 16;
constexpr uint32_t uart = 0x10000000;

// Decode at the pin, independently of bus transactions and CPU retirement.
struct Receiver {
    std::string text;
    unsigned phase = 0, byte = 0;
    bool level = true;

    void sample(bool tx) {
        if (!phase && tx) return;
        if (phase % baud_divisor == 0) {
            level = tx;
            const unsigned bit = phase / baud_divisor;
            if (bit == 9) {
                SIM_CHECK(tx, "UART stop bit");
            } else if (bit != 0) {
                byte |= unsigned(tx) << (bit - 1);
            }
        }
        SIM_CHECK_EQ(tx, level, "UART bit held for the full baud interval");
        if (++phase == baud_divisor * 10) {
            text.push_back(static_cast<char>(byte));
            phase = byte = 0;
        }
    }
};

void boot(VRv32Soc& dut, bool fault) {
    sim::apply_sync_reset(dut);
    SIM_CHECK(!dut.halted && !dut.exit_valid && !dut.exit_code && !dut.gpio && dut.tx,
              "boot state");
    Receiver rx;
    std::string sent;
    unsigned retired = 0, traps = 0, failures = 0, exits = 0, timer_reads = 0;
    unsigned mul = 0, remu = 0, div = 0, stalls = 0;
    bool byte_store = false, half_store = false, pending = false;
    uint32_t stalled_word = 0;
    const auto start = sim::cycle;
    while (!dut.halted && sim::cycle - start < 20000) {
        if (pending) {
            SIM_CHECK(dut.d_valid && dut.d_addr == uart && dut.d_wstrb == 1,
                      "hold UART request through backpressure");
            SIM_CHECK_EQ(dut.d_wdata, stalled_word, "hold UART byte through backpressure");
        }
        pending = dut.d_valid && dut.d_addr == uart && !dut.d_ready;
        if (pending) {
            ++stalls;
            stalled_word = dut.d_wdata;
        }
        if (dut.d_valid && dut.d_ready) {
            if (dut.d_fault) {
                SIM_CHECK(fault && dut.d_addr == 0x800 && dut.d_wstrb == 15,
                          "only the ROM store may fault");
                ++failures;
            } else if (dut.d_addr == uart) {
                SIM_CHECK_EQ(dut.d_wstrb, 1u, "byte write to UART");
                sent.push_back(static_cast<char>(dut.d_wdata));
            } else if (dut.d_addr == uart + 12) {
                SIM_CHECK_EQ(dut.d_rdata, sim::cycle - start, "cycle counter at handshake");
                ++timer_reads;
            } else if (dut.d_addr == uart + 16) {
                SIM_CHECK_EQ(dut.d_wstrb, 15u, "host exit is a word store");
                SIM_CHECK_EQ(dut.d_wdata, 0u, "firmware host exit code");
                ++exits;
            } else if (dut.d_addr >= 0x1000 && dut.d_addr < 0x2000) {
                byte_store |= dut.d_wstrb == 2;
                half_store |= dut.d_wstrb == 12;
            }
        }
        if (dut.retire_valid) {
            if (!retired) SIM_CHECK_EQ(dut.retire_pc, 0u, "reset vector");
            ++retired;
            const uint32_t insn = dut.retire_insn;
            if ((insn & 0xfe00007f) == 0x02000033) {
                const unsigned op = (insn >> 12) & 7;
                mul += op == 0;
                div += op == 4;
                remu += op == 7;
            }
            if (dut.retire_trap) {
                ++traps;
                SIM_CHECK_EQ(dut.retire_cause, fault ? 7 : 3, "terminal trap cause");
                SIM_CHECK(!dut.retire_rd && !dut.retire_data, "trap has no writeback");
                if (fault) {
                    SIM_CHECK_EQ(insn & 0x707f, 0x2023u, "faulting sw");
                } else {
                    SIM_CHECK_EQ(insn, 0x00100073u, "terminal ebreak");
                }
            }
        }
        sim::tick(dut, dut.clk);
        rx.sample(dut.tx);
    }
    SIM_CHECK(dut.halted && traps == 1, "terminal trap before timeout");
    const auto active_clocks = sim::cycle - start;
    for (unsigned n = 0; n < 16; ++n) {
        SIM_CHECK(!dut.retire_valid && !dut.d_valid && dut.halted && dut.tx,
                  "halt is quiescent");
        sim::tick(dut, dut.clk);
    }
    SIM_CHECK(!rx.phase && rx.text == sent, "pin stream matches accepted writes");
    if (fault) {
        SIM_CHECK(failures == 1 && exits == 0 && !dut.exit_valid, "no false success on fault");
        SIM_CHECK(dut.gpio == 0xa1 && sent.empty(), "no younger side effects");
    } else {
        SIM_CHECK(dut.exit_valid && !dut.exit_code && exits == 1, "host exit signal");
        SIM_CHECK(dut.gpio == 0x54 && timer_reads == 2, "GPIO and timer");
        SIM_CHECK(mul && remu && div && byte_store && half_store, "RV32IM workload coverage");
        SIM_CHECK(stalls && rx.text == "Syl RV32IM 00587354\n", "serial checksum with stalls");
        std::cout << rx.text;
    }
    std::cout << "PASS Rv32Soc " << (fault ? "ROM fault" : "firmware") << " retired=" << retired
              << " uart_stalls=" << stalls << " active_clocks=" << active_clocks << '\n';
}
}

int main(int argc, char** argv) {
    const bool fault = argc == 2 && std::string(argv[1]) == "--fault";
    SIM_CHECK(argc == 1 || fault, "unexpected argument");
    VRv32Soc dut;
    boot(dut, fault);
    if (!fault) boot(dut, false); // warm reset with dirty SRAM
    dut.final();
}

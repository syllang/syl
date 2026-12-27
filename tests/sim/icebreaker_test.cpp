#include "common/sim_harness.hpp"
#include "VIcebreakerLogger.h"
#include <array>
#include <fstream>

// Interact only through the five board pins. Sample as a 115200 baud
// host would, independently of the rounded integer divider in hardware.
static unsigned read_byte(VIcebreakerLogger& dut) {
    constexpr unsigned clock = 12000000, baud = 115200, ticks = 104;
    std::array<unsigned, 10 * ticks + 1> line{};
    for (auto& sample : line) {
        sim::tick(dut, dut.clk);
        SIM_CHECK(dut.error_n, "log readback");
        sample = dut.tx;
    }
    unsigned frame = 0;
    for (unsigned bit = 0; bit < 10; ++bit) {
        const unsigned center = ((2 * bit + 1) * clock + baud) / (2 * baud);
        frame |= line[center] << bit;
    }
    SIM_CHECK_EQ(frame & 0x201u, 0x200u, "start and stop");
    for (unsigned i = 0; i < 10 * ticks; ++i) {
        SIM_CHECK_EQ(line[i], (frame >> (i / ticks)) & 1u, "stable for a whole bit");
    }
    SIM_CHECK(line.back(), "idle after stop");
    return (frame >> 1) & 255;
}

int main(int argc, char** argv) {
    SIM_CHECK(argc == 2, "pass serial capture path");
    std::ofstream capture(argv[1], std::ios::binary);
    SIM_CHECK(capture, "open serial capture");
    VIcebreakerLogger dut;
    auto idle = [&](bool button_n, unsigned cycles) {
        dut.button_n = button_n;
        for (unsigned i = 0; i < cycles; ++i) {
            sim::tick(dut, dut.clk);
            SIM_CHECK(dut.tx && dut.led_n && dut.error_n, "idle and both LEDs off");
        }
    };
    // Button bounces before release. Two sync edges, 2^17 quiet clocks,
    // one FIFO write and the next edge launches the first start bit.
    constexpr unsigned release = 2 + (1 << 17) + 1;
    idle(false, 4);
    idle(true, 10000);
    idle(false, 1);
    idle(true, release);
    SIM_CHECK_EQ(read_byte(dut), 'S', "first header");
    for (unsigned i = 0; i < 21; ++i) sim::tick(dut, dut.clk);
    SIM_CHECK(!dut.tx, "transmitting before button reset");
    idle(false, 3);
    idle(true, release);

    // Run through both edges of the green heartbeat and eight sequence wraps.
    for (unsigned record = 0; record < 2048; ++record) {
        const unsigned seq = record & 255;
        for (unsigned expected : std::array<unsigned, 4>{'S', 'Y', seq, seq ^ 255}) {
            const unsigned byte = read_byte(dut);
            SIM_CHECK_EQ(byte, expected, "framing and lane order");
            capture.put(static_cast<char>(byte));
        }
        SIM_CHECK_EQ(dut.led_n, !((record + 1) & 1024u), "readback heartbeat");
    }
    idle(false, 1);
    capture.close();
    SIM_CHECK(capture, "write serial capture");
    dut.final();
}

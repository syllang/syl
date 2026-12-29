#pragma once
#include "sim_harness.hpp"
#include <array>

constexpr unsigned half = TEST_HALF_PERIOD;
constexpr unsigned limit = TEST_WAIT_LIMIT;
enum Status { Success, Nack, Timeout, Conflict, Invalid };

// A register file on the other end of an open-drain bus. Only the observed
// wire transitions and released/pulled-low pins determine the transaction.
struct Target {
    static constexpr unsigned address = 0x52;
    std::array<std::uint8_t, 256> memory{};
    std::uint8_t pointer = 0;
    unsigned starts = 0, restarts = 0, stops = 0, received = 0;
    unsigned read_acks = 0, read_nacks = 0;
    unsigned reject = 0, stretch = 0;
    bool active = false;

    template<class Dut>
    void tick(Dut& dut) {
        dut.scl_in = scl;
        dut.sda_in = sda;
        const bool pulled_low = dut.scl_low;
        sim::tick(dut, dut.clk);

        if (pulled_low && !dut.scl_low) delay = stretch;
        if (delay) {
            SIM_CHECK(!dut.scl_low, "allow target to stretch");
            --delay;
            return;
        }
        const bool clock = !dut.scl_low;
        const bool data = !dut.sda_low && !reply_low;
        if (clock != scl) {
            SIM_CHECK_EQ(data, sda, "SDA held through SCL edge");
            SIM_CHECK(sim::cycle - edge >= half, "minimum SCL pulse or START hold");
            edge = sim::cycle;
            if (clock) {
                SIM_CHECK(active, "clocks inside transaction");
                sample(dut.sda_low);
            } else {
                reply_low = drive();
            }
        } else if (scl && data != sda) {
            // Raising SCL to generate a repeated START or STOP looks like
            // the first data bit until SDA changes with SCL still high.
            SIM_CHECK(sim::cycle - edge >= half, "START or STOP setup");
            SIM_CHECK(!active || bits == 1, "transaction boundary between bytes");
            edge = sim::cycle;
            if (!data) {
                ++starts;
                if (active) ++restarts;
                active = need_address = true;
                sending = false;
                bits = word = 0;
            } else {
                SIM_CHECK(active, "STOP after START");
                ++stops;
                active = false;
            }
        }
        scl = clock;
        sda = !dut.sda_low && !reply_low;
    }

private:
    std::uint64_t edge = 0;
    unsigned delay = 0, bits = 0, word = 0;
    bool scl = true, sda = true, reply_low = false;
    bool sending = false, need_address = true, need_index = true;

    void sample(bool controller_low) {
        if (++bits <= 8) {
            if (sending) SIM_CHECK(!controller_low, "release SDA for target data");
            word = (word << 1) | sda;
        } else if (sending) {
            ++pointer;
            if (sda) {
                ++read_nacks;
                sending = false;
            } else {
                ++read_acks;
            }
        } else {
            SIM_CHECK(!controller_low, "release SDA for target ACK");
            ++received;
            if (sda) return;
            if (need_address) {
                sending = word & 1;
                need_address = false;
                need_index = true;
            } else if (need_index) {
                pointer = word;
                need_index = false;
            } else {
                memory[pointer++] = word;
            }
        }
    }

    bool drive() {
        if (bits == 9) bits = word = 0;
        if (bits == 8)
            return !sending && (!need_address || (word >> 1) == address) && reject != received + 1;
        return sending && !(memory[pointer] & (0x80 >> bits));
    }
};

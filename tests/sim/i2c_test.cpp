#include "common/i2c_test.hpp"
#ifdef TEST_REGISTER
#include "VI2cRegisterController.h"
using Controller = VI2cRegisterController;
#else
#include "VI2cController.h"
using Controller = VI2cController;
enum Operation { Start, Write, ReadAck, ReadNack, Stop };
#endif

int main() {
    Controller dut;
    dut.req_valid = dut.rsp_ready = 0;
    dut.scl_in = dut.sda_in = 1;
    sim::apply_sync_reset(dut);

    Target bus;
    bool fault = false, scl_stuck = false, sda_stuck = false;
    auto tick = [&] {
        if (!fault) return bus.tick(dut);
        dut.scl_in = !dut.scl_low && !scl_stuck;
        dut.sda_in = !dut.sda_low && !sda_stuck;
        sim::tick(dut, dut.clk);
    };
    auto issue = [&] {
        SIM_CHECK(dut.req_ready && !dut.rsp_valid, "ready before request");
        dut.req_valid = 1;
        dut.rsp_ready = 0;
        tick();
        dut.req_valid = 0;
#ifdef TEST_REGISTER
        dut.address ^= 127;
        dut.index ^= 255;
        dut.wdata ^= 255;
        dut.read ^= 1;
#else
        dut.op = 7;
        dut.tx_data ^= 255;
#endif
    };
    auto await_response = [&] {
        for (unsigned i = 0; i < 128 * limit && !dut.rsp_valid; ++i) {
            SIM_CHECK(!dut.req_ready, "cannot overlap commands");
            tick();
        }
        SIM_CHECK(dut.rsp_valid, "bounded response");
    };
    auto finish = [&](Status status, unsigned value, bool owned) {
        await_response();
        const unsigned stalls = sim::cycle % 13;
        for (unsigned i = 0; i <= stalls; ++i) {
            SIM_CHECK(dut.rsp_valid && !dut.req_ready, "stable response");
            SIM_CHECK_EQ(dut.status, status, "command result");
#ifdef TEST_REGISTER
            SIM_CHECK_EQ(dut.rdata, value, "register data");
#else
            SIM_CHECK_EQ(dut.rx_data, value, "byte data");
#endif
            SIM_CHECK_EQ(dut.scl_low, owned, "hold SCL across commands");
            SIM_CHECK(!dut.sda_low, "release SDA across commands");
            dut.rsp_ready = i == stalls;
            tick();
        }
        SIM_CHECK(!dut.rsp_valid && dut.req_ready, "one result per request");
    };
    auto reset = [&] {
        dut.rst = 1;
        dut.eval();
        SIM_CHECK(!dut.req_ready && !dut.rsp_valid, "no transfers in reset");
        sim::apply_sync_reset(dut);
        SIM_CHECK(dut.req_ready && !dut.rsp_valid && !dut.sda_low && !dut.scl_low,
                  "reset aborts command and releases wires");
    };

#ifdef TEST_REGISTER
    auto begin = [&](bool read, unsigned index, unsigned data) {
        dut.read = read;
        dut.address = Target::address;
        dut.index = index;
        dut.wdata = data;
        issue();
    };
    for (unsigned i = 0; i < 256; ++i) {
        bus.stretch = i % 3;
        begin(false, i, i ^ 0x57);
        finish(Success, 0, false);
        SIM_CHECK_EQ(bus.memory[i], i ^ 0x57, "indexed write");
    }
    for (unsigned i = 0; i < 256; ++i) {
        begin(true, i, 0xbe);
        finish(Success, i ^ 0x57, false);
    }
    SIM_CHECK_EQ(bus.starts, 768, "START count");
    SIM_CHECK_EQ(bus.restarts, 256, "repeated START reads");
    SIM_CHECK_EQ(bus.read_nacks, 256, "end single-byte reads with NACK");
    SIM_CHECK_EQ(bus.stops, 512, "STOP count");
    // Reject either address, the index or the value. A NACK must be
    // followed by a STOP, with no further write or read on this request.
    for (unsigned i = 1; i <= 4; ++i) {
        bus.reject = bus.received + (i == 4 ? 3 : i);
        begin(i == 4, 42, 0);
        finish(Nack, 0, false);
        SIM_CHECK_EQ(bus.received, bus.reject, "abort upon NACK");
        SIM_CHECK_EQ(bus.memory[42], 42 ^ 0x57, "failed write");
        SIM_CHECK_EQ(bus.stops, 512 + i, "STOP after NACK");
    }
    bus.reject = 0;
    begin(true, 42, 0);
    finish(Success, 42 ^ 0x57, false);

    fault = scl_stuck = true;
    begin(false, 3, 7);
    finish(Timeout, 0, false);
    scl_stuck = false;
    // The unattached target NACKs. Block SCL on the following STOP.
    begin(true, 6, 0);
    unsigned pulses = 0;
    for (unsigned i = 0; i < 32 * limit && pulses < 9; ++i) {
        const bool low = dut.scl_low;
        tick();
        if (low && !dut.scl_low) ++pulses;
    }
    SIM_CHECK_EQ(pulses, 9, "address transfer");
    for (unsigned i = 0; i < limit && !dut.scl_low; ++i) tick();
    scl_stuck = true;
    finish(Timeout, 0, false);
    scl_stuck = false;
    begin(true, 6, 0);
    for (unsigned i = 0; i < 4 * half + 12; ++i) tick();
    SIM_CHECK(!dut.rsp_valid, "reset mid-transfer");
    reset();
#else
    auto command = [&](unsigned op, unsigned tx = 0, Status result = Success,
                       unsigned rx = 0, bool owned = true) {
        dut.op = op;
        dut.tx_data = tx;
        issue();
        finish(result, rx, owned);
    };
    auto address = [&](bool read) {
        command(Start);
        command(Write, (Target::address << 1) | read);
    };
    for (unsigned op = 1; op < 8; ++op) command(op, 0, Invalid, 0, false);
    address(false);
    command(Write, 0xf1);
    for (unsigned i = 0; i < 256; ++i) {
        bus.stretch = i % 3;
        command(Write, i);
        SIM_CHECK_EQ(bus.memory[(0xf1 + i) & 255], i, "sequential write");
    }
    command(Stop, 0, Success, 0, false);
    address(false);
    command(Write, 0xf1);
    address(true);
    for (unsigned i = 0; i < 256; ++i)
        command(i == 255 ? ReadNack : ReadAck, 0xa5, Success, i);
    command(Stop, 0, Success, 0, false);
    SIM_CHECK_EQ(bus.starts, 3, "START count");
    SIM_CHECK_EQ(bus.restarts, 1, "repeated START");
    SIM_CHECK_EQ(bus.stops, 2, "STOP count");
    SIM_CHECK_EQ(bus.read_acks, 255, "ACK between bytes");
    SIM_CHECK_EQ(bus.read_nacks, 1, "end read with NACK");

    command(Start);
    command(7, 0, Invalid);
    command(Write, 0xe0, Nack);
    command(Stop, 0, Success, 0, false);
    fault = sda_stuck = true;
    command(Start, 0, Timeout, 0, false);
    sda_stuck = false;
    command(Start);
    scl_stuck = true;
    command(Write, 0x70, Timeout, 0, false);
    scl_stuck = false;
    command(Start);
    sda_stuck = true;
    command(Write, 0xff, Conflict, 0, false);
    sda_stuck = false;
    command(Start);
    sda_stuck = true;
    command(Stop, 0, Timeout, 0, false);
    sda_stuck = false;
    command(Start);
    dut.op = Write;
    dut.tx_data = 0x15;
    issue();
    for (unsigned i = 0; i < 4 * half; ++i) tick();
    SIM_CHECK(!dut.rsp_valid, "reset mid-byte");
    reset();
    dut.op = Start;
    issue();
    await_response();
    reset();
#endif
    dut.final();
}

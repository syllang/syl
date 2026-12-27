#include "common/sim_harness.hpp"

#ifdef TEST_ECHO
#include "VBusEchoTest.h"
int main() {
    VBusEchoTest dut;
    dut.req_valid = dut.rsp_ready = 0;
    sim::apply_sync_reset(dut);
    for (unsigned beat = 0; beat < 256; ++beat) {
        dut.data = 0xf00d ^ (beat * 129);
        dut.req_valid = 1;
        dut.rsp_ready = 0;
        for (unsigned wait = 0; wait < beat % 5; ++wait) {
            dut.eval();
            SIM_CHECK_EQ(dut.req_ready, 0, "echo stall reaches upstream");
            SIM_CHECK_EQ(dut.rsp_valid, 0, "unaccepted request cannot retire");
            sim::tick(dut, dut.clk);
        }
        dut.rsp_ready = 1;
        dut.eval();
        SIM_CHECK(dut.req_ready && dut.rsp_valid && !dut.err, "immediate echo");
        SIM_CHECK_EQ(dut.result, dut.data, "response belongs to this request");
        sim::tick(dut, dut.clk);
    }
    dut.req_valid = 0;
    dut.eval();
    SIM_CHECK_EQ(dut.rsp_valid, 0, "no duplicate response after echo");
    dut.final();
}
#else
#include "VSimpleBusDecoder.h"

int main() {
    VSimpleBusDecoder dut;
    // Regions 0x00, 0x20 and 0x40, each 16 bytes.
    dut.bases = 0x402000;
    dut.masks = 0xf0f0f0;
    dut.up_write = 1;
    dut.up_wdata = 0xb37c;
    dut.up_wstrb = 2;
    dut.up_req_valid = 0;
    dut.up_rsp_ready = 0;
    dut.ports_req_ready = 0;
    dut.ports_rsp_valid = 0;
    dut.ports_rdata = 0x345623451234ULL;
    dut.ports_err = 2;
    sim::apply_sync_reset(dut);
    for (unsigned i = 0; i < 3; ++i) {
        const unsigned selected = 1 << i;
        dut.up_addr = i * 32 + 9;
        dut.up_req_valid = 1;
        dut.up_rsp_ready = 0;
        dut.ports_req_ready = 7 ^ selected;
        dut.ports_rsp_valid = 0;
        dut.eval();
        SIM_CHECK_EQ(dut.ports_req_valid, selected, "one target sees the request");
        SIM_CHECK_EQ(dut.up_req_ready, 0, "selected target applies backpressure");
        SIM_CHECK_EQ((dut.ports_wstrb >> (i * 2)) & 3, 2, "byte enables");
        SIM_CHECK_EQ((dut.ports_wdata >> (i * 16)) & 65535, 0xb37c, "write data");
        SIM_CHECK_EQ((dut.ports_addr >> (i * 8)) & 255, dut.up_addr, "address");
        sim::tick(dut, dut.clk);
        dut.up_rsp_ready = 1;
        dut.ports_rsp_valid = selected;
        dut.eval();
        SIM_CHECK_EQ(dut.up_rsp_valid, 0, "early response cannot retire a blocked request");
        sim::tick(dut, dut.clk);
        dut.up_rsp_ready = 0;
        dut.ports_rsp_valid = 0;
        dut.ports_req_ready = 7;
        sim::tick(dut, dut.clk);
        dut.up_addr = 0xff;
        dut.ports_rsp_valid = 7 ^ selected;
        dut.eval();
        SIM_CHECK_EQ(dut.ports_req_valid, 0, "only one outstanding transaction");
        SIM_CHECK_EQ(dut.up_rsp_valid, 0, "ignore non-owner responses");
        dut.ports_rsp_valid = 7;
        for (unsigned j = 0; j < 4; ++j) {
            sim::tick(dut, dut.clk);
            SIM_CHECK_EQ(dut.up_rsp_valid, 1, "response pending");
            SIM_CHECK_EQ(dut.up_rdata, 0x1234 + 0x1111 * i, "route retained");
            SIM_CHECK_EQ(dut.up_err, i == 1, "selected error");
            SIM_CHECK_EQ(dut.ports_rsp_ready, 0, "response stall");
        }
        dut.up_rsp_ready = 1;
        dut.eval();
        SIM_CHECK_EQ(dut.ports_rsp_ready, selected, "only owner can retire");
        sim::tick(dut, dut.clk);
    }
    dut.eval();
    SIM_CHECK_EQ(dut.ports_req_valid, 0, "miss has no side effects");
    SIM_CHECK(dut.up_req_ready && dut.up_rsp_valid && dut.up_err, "local error response");
    sim::tick(dut, dut.clk);
    dut.up_rsp_ready = 0;
    sim::tick(dut, dut.clk);
    dut.up_addr = 0x21;
    dut.eval();
    SIM_CHECK(dut.up_rsp_valid && dut.up_err && !dut.up_req_ready, "stalled miss retained");
    SIM_CHECK_EQ(dut.ports_req_valid | dut.ports_rsp_ready, 0, "miss never touches targets");
    dut.up_rsp_ready = 1;
    sim::tick(dut, dut.clk);
    dut.bases = 0;
    dut.up_addr = 3;
    dut.eval();
    SIM_CHECK_EQ(dut.ports_req_valid, 1, "overlap chooses lowest target");
    SIM_CHECK_EQ(dut.ports_rsp_ready, 1, "zero-latency response");
    dut.final();
}
#endif

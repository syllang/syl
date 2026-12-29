#include "TimerCsr.h"
#include "VTimerCsr.h"
#include "verilated.h"
#include <cstdint>
#include <iostream>

// Software word model. Drive complete requests until accepted, and vary the live
// inputs independently while responses are backpressured.
int main() {
    VTimerCsr dut;
    uint32_t rng = 0x237acad5u;
    auto random = [&]() {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        return rng;
    };

    uint32_t control = 0, events = 0, response = 0;
    bool pending = false, error = false, queued = false, reload = false;
    unsigned control_masks = 0, status_masks = 0, stalled = 0, errors = 0;
    constexpr uint8_t addresses[] = {
        SYL_TIMERCSR_CONTROL_OFFSET, SYL_TIMERCSR_STATUS_OFFSET,
        SYL_TIMERCSR_CONTROL_OFFSET, SYL_TIMERCSR_STATUS_OFFSET,
        SYL_TIMERCSR_COUNT_OFFSET, 1, 12, 255,
    };
    for (unsigned cycle = 0; cycle < 4096; ++cycle) {
        auto check = [&](const char *phase) {
            bool ready = !dut.rst && (!pending || dut.bus_rsp_ready);
            bool valid = pending && !dut.rst;
            if (dut.bus_req_ready == ready && dut.bus_rsp_valid == valid &&
                (!valid || (dut.bus_err == error && dut.bus_rdata == response)) &&
                dut.rw_control_enable == (control & SYL_TIMERCSR_CONTROL_ENABLE_MASK) &&
                dut.rw_control_divider == (control >> SYL_TIMERCSR_CONTROL_DIVIDER_SHIFT) &&
                dut.w1c_status_events == (events >> SYL_TIMERCSR_STATUS_EVENTS_SHIFT) &&
                dut.pulse_control_reload == reload)
                return true;
            std::cerr << "cycle " << cycle << " " << phase << ", address "
                      << unsigned(dut.bus_addr) << ", expected data " << std::hex
                      << response << ", got " << dut.bus_rdata << "\n";
            return false;
        };

        if (!queued) {
            queued = (random() & 3u) != 0;
            dut.bus_addr = addresses[random() % 8];
            dut.bus_write = random() & 1u;
            dut.bus_wstrb = random() & 15u;
            dut.bus_wdata = random();
        }
        dut.clk = 0;
        dut.rst = cycle % 193 == 0;
        dut.bus_req_valid = queued;
        dut.bus_rsp_ready = random() & 1u;
        dut.ro_count_value = random();
        dut.ro_status_busy = random() & 1u;
        dut.set_status_events = random() % 4 == 0 ? random() & 7u : 0;
        dut.eval();
        if (cycle && !check("before edge")) return 1;

        reload = false;
        if (dut.rst) {
            control = SYL_TIMERCSR_CONTROL_RESET;
            events = SYL_TIMERCSR_STATUS_RESET;
            pending = queued = false;
        } else {
            if (pending && !dut.bus_rsp_ready) ++stalled;
            if (dut.bus_rsp_ready) pending = false;
            if (queued && !pending) {
                queued = false;
                pending = true;
                error = false;
                response = 0;
                uint32_t mask = 0;
                for (unsigned i = 0; i < 4; ++i)
                    if (dut.bus_wstrb & (1u << i)) mask |= 0xffu << (8 * i);
                const uint32_t data = dut.bus_wdata & mask;
                switch (dut.bus_addr) {
                case SYL_TIMERCSR_CONTROL_OFFSET:
                    if (dut.bus_write) {
                        control_masks |= 1u << dut.bus_wstrb;
                        control = (control & ~mask) | (data & SYL_TIMERCSR_CONTROL_RW_BITS);
                        reload = (data & SYL_TIMERCSR_CONTROL_PULSE_BITS) != 0;
                    } else response = control;
                    break;
                case SYL_TIMERCSR_STATUS_OFFSET:
                    if (dut.bus_write) {
                        status_masks |= 1u << dut.bus_wstrb;
                        events &= ~(data & SYL_TIMERCSR_STATUS_W1C_BITS);
                    } else response = events | dut.ro_status_busy;
                    break;
                case SYL_TIMERCSR_COUNT_OFFSET:
                    if (dut.bus_write) error = true;
                    else response = dut.ro_count_value;
                    break;
                default:
                    error = true;
                }
                if (error) ++errors;
            }
            events |= uint32_t(dut.set_status_events) << SYL_TIMERCSR_STATUS_EVENTS_SHIFT;
        }
        dut.clk = 1;
        dut.eval();
        if (!check("after edge")) return 1;
    }
    dut.final();
    if (control_masks != 0xffff || status_masks != 0xffff || !stalled || !errors) {
        std::cerr << "incomplete strobe, stall or error coverage\n";
        return 1;
    }
    std::cout << "PASS 4096 cycles and every byte mask\n";
}

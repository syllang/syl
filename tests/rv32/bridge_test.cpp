// Keep a single pin list on both sides of the ctypes boundary. The Python
// harness settles the two memory responses before sampling the rising edge.
#ifdef TEST_SOC
#include "VRv32Soc.h"
using Design = VRv32Soc;
#define PORT_IN(P)
#define PORT_OUT(P) P(d_ready) P(d_rdata) P(d_fault) P(exit_valid) P(exit_code) P(gpio) P(tx)
#else
#include "VRv32Core.h"
using Design = VRv32Core;
#define PORT_IN(P) P(i_ready) P(i_rdata) P(i_fault) P(d_ready) P(d_rdata) P(d_fault)
#define PORT_OUT(P) P(i_valid) P(i_addr)
#endif
#include "verilated_vcd_c.h"

#define INPUTS(P) P(clk) P(rst) PORT_IN(P)
#define OUTPUTS(P) PORT_OUT(P) P(d_valid) P(d_addr) P(d_wstrb) P(d_wdata) \
    P(retire_valid) P(retire_pc) P(retire_insn) P(retire_rd) P(retire_data) \
    P(retire_trap) P(retire_cause) P(halted)

struct Simulation {
    VerilatedContext context;
    Design dut;
    VerilatedVcdC trace;

    Simulation() : dut(single_thread()) {}

    VerilatedContext* single_thread() {
        context.threads(1);
        return &context;
    }
};

#define NAME(port) #port " "
extern "C" const char* input_names() { return INPUTS(NAME); }
extern "C" const char* output_names() { return OUTPUTS(NAME); }

extern "C" Simulation* sim_create(const char* path) {
    auto* sim = new Simulation;
    if (path) {
        sim->context.traceEverOn(true);
        sim->dut.trace(&sim->trace, 16);
        sim->trace.open(path);
    }
    return sim;
}

extern "C" void sim_eval(Simulation* sim, uint32_t* pins, bool record) {
#define DRIVE(port) sim->dut.port = *pins++;
#define SAMPLE(port) *pins++ = sim->dut.port;
    INPUTS(DRIVE)
    sim->dut.eval();
    OUTPUTS(SAMPLE)
    if (record) {
        if (sim->trace.isOpen()) sim->trace.dump(sim->context.time());
        sim->context.timeInc(1);
    }
}

extern "C" void sim_destroy(Simulation* sim) {
    sim->dut.final();
    sim->trace.close();
    delete sim;
}

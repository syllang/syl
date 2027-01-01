#include "VRing.h"
#include <chrono>
#include <cinttypes>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>
#include <filesystem>
#include <iterator>

using Clock = std::chrono::steady_clock;
using Ns = std::chrono::nanoseconds;

int main(int argc, char** argv) {
    if (argc != 3) return 2;
    const bool detail = std::string(argv[1]) == "detail";
    if (!detail && std::string(argv[1]) != "hot") return 2;
    const uint64_t cycles = std::strtoull(argv[2], nullptr, 10);
    const auto cold = Clock::now();
    VerilatedContext context;
    context.threads(T10_WORKERS);
    VRing d(&context);
    if (d.threads() != T10_WORKERS || context.threads() != T10_WORKERS) return 3;
    std::vector<uint64_t> raw;
    if (detail) raw.reserve(cycles * T10_TILES);
    uint64_t digest = 0;
    d.clk = 0;
    d.eval();
    using Tasks = std::filesystem::directory_iterator;
    const auto tasks = std::distance(Tasks("/proc/self/task"), Tasks());
    if (tasks != T10_WORKERS) return 6;
    const auto start = Clock::now();
    for (uint64_t cycle = 0; cycle < cycles; ++cycle) {
        d.clk = 0;
        d.rst = cycle < 4;
        d.word = cycle;
        d.eval();
        const uint64_t values[] = { TX_PORTS };
        for (unsigned j = 0; j < T10_TILES; ++j) {
            digest += values[j] * (2 * (cycle * T10_TILES + j) + 1);
            if (detail) raw.push_back(values[j]);
        }
        d.clk = 1;
        d.eval();
    }
    const auto end = Clock::now();
    d.final();
    if (context.gotFinish() || context.gotError()) return 4;
    if (detail) {
        FILE* out = std::fopen("rtl.bin", "wb");
        if (!out || std::fwrite(raw.data(), 8, raw.size(), out) != raw.size()
            || std::fclose(out)) return 5;
    }
    std::printf("{\"backend\":\"verilator\",\"threads\":%u,\"cycles\":%" PRIu64
                ",\"digest\":%" PRIu64 ",\"hot_ns\":%" PRIu64 ",\"setup_ns\":%" PRIu64 "}\n",
                unsigned(T10_WORKERS), cycles, digest,
                uint64_t(std::chrono::duration_cast<Ns>(end-start).count()),
                uint64_t(std::chrono::duration_cast<Ns>(start-cold).count()));
}

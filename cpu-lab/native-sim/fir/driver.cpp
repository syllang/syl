#include "VFirTree.h"
#include <chrono>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <string>
#include <vector>

using Clock = std::chrono::steady_clock;

int main(int argc, char** argv) {
    static_assert(__BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__);
    if (argc != 3) return 2;
    std::string mode(argv[1]);
    if (mode != "detail" && mode != "raw" && mode != "hot") return 2;
    const bool capture = mode != "hot";
    const auto bytes = std::filesystem::file_size(argv[2]);
    if (bytes % 2 || !bytes || bytes > 2 * 65572) return 3;
    std::vector<uint16_t> words(bytes / 2);
    std::ifstream input(argv[2], std::ios::binary);
    if (!input.read(reinterpret_cast<char*>(words.data()), bytes)) return 3;
    VerilatedContext context;
    context.threads(FIR_THREADS);
    VFirTree dut(&context);
    dut.clk = 0;
    dut.eval();
    using Tasks = std::filesystem::directory_iterator;
    if (dut.threads() != FIR_THREADS || context.threads() != FIR_THREADS
        || std::distance(Tasks("/proc/self/task"), Tasks()) != FIR_THREADS) return 4;

    std::vector<uint16_t> raw;
    if (capture) raw.reserve(words.size() * FIR_WIDTH);
    uint64_t digest = 0;
    const auto start = Clock::now();
    for (size_t t = 0; t < words.size(); ++t) {
        dut.clk = 0;
        dut.rst = (words[t] >> 13) & 1;
        dut.boost = (words[t] >> 14) & 1;
        dut.rx1 = words[t] & 8191;
        dut.eval();
        // OBSERVE
        dut.clk = 1;
        dut.eval();
    }
    const auto end = Clock::now();
    dut.final();
    if (context.gotFinish() || context.gotError()) return 5;
    if (capture) {
        std::ofstream file("rtl.bin", std::ios::binary);
        file.write(reinterpret_cast<const char*>(raw.data()), raw.size() * 2);
        file.close();
        if (!file) return 6;
    }
    std::cout << "{\"backend\":\"verilator\",\"mode\":\"" << mode
              << "\",\"threads\":" << FIR_THREADS << ",\"cycles\":" << words.size()
              << ",\"digest\":" << digest << ",\"hot_ns\":"
              << std::chrono::duration_cast<std::chrono::nanoseconds>(end-start).count()
              << "}\n";
}

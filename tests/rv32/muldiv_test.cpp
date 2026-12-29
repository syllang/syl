#include "VRv32MulDiv.h"

#include <array>
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <random>

// Widen before arithmetic, including INT_MIN / -1. Convert negative products
// to unsigned before shifting to keep the high-half oracle portable.
static std::int64_t signed_word(std::uint32_t a) {
    return a < 0x80000000u ? a : std::int64_t{a} - (std::int64_t{1} << 32);
}

static std::uint32_t reference(unsigned op, std::uint32_t a, std::uint32_t b) {
    const auto x = signed_word(a);
    const auto y = signed_word(b);
    switch (op) {
    case 0: return a * b;
    case 1: return static_cast<std::uint64_t>(x * y) >> 32;
    case 2: return static_cast<std::uint64_t>(x * b) >> 32;
    case 3: return (std::uint64_t{a} * b) >> 32;
    case 4: return b ? static_cast<std::uint32_t>(x / y) : UINT32_MAX;
    case 5: return b ? a / b : UINT32_MAX;
    case 6: return b ? static_cast<std::uint32_t>(x % y) : a;
    case 7: return b ? a % b : a;
    default: std::abort();
    }
}

static void tick(VRv32MulDiv &dut) {
    dut.clk = 1;
    dut.eval();
    dut.clk = 0;
    dut.eval();
}

static void check_ready(const VRv32MulDiv &dut, bool expected, unsigned cycle) {
    if (dut.ready != expected) {
        std::cerr << "op " << unsigned(dut.op) << " cycle " << cycle
                  << " expected ready=" << expected << '\n';
        std::exit(1);
    }
}

static void check(VRv32MulDiv &dut, unsigned op, std::uint32_t a, std::uint32_t b) {
    dut.valid = 1;
    dut.op = op;
    dut.lhs = a;
    dut.rhs = b;
    dut.eval();
    for (unsigned i = 0; i < 33; ++i) {
        check_ready(dut, false, i);
        tick(dut);
    }
    check_ready(dut, true, 33);
    const auto expected = reference(op, a, b);
    if (dut.result != expected) {
        std::cerr << "op " << op << std::hex << " lhs=" << a << " rhs=" << b
                  << " expected=" << expected << " got=" << dut.result << '\n';
        std::exit(1);
    }
    tick(dut);
    check_ready(dut, false, 34);
}

int main() {
    VRv32MulDiv dut;
    dut.clk = 0;
    dut.valid = 0;
    dut.rst = 1;
    tick(dut);
    dut.rst = 0;

    // Cancel at every stage, including the cycle with a pending result.
    for (unsigned delay = 0; delay <= 33; ++delay) {
        dut.valid = 1;
        dut.op = 6;
        dut.lhs = 0x80000001;
        dut.rhs = 7;
        for (unsigned i = 0; i < delay; ++i) tick(dut);
        dut.rst = 1;
        dut.eval();
        check_ready(dut, false, delay);
        tick(dut);
        dut.valid = 0;
        dut.rst = 0;
        for (unsigned i = 0; i < 35; ++i) {
            tick(dut);
            check_ready(dut, false, i);
        }
        check(dut, 2, 0x80000000, 0xffffffff);
    }

    constexpr std::array<std::uint32_t, 12> boundary = {
        0, 1, 2, 3, 7, 0x7ffffffe, 0x7fffffff, 0x80000000,
        0x80000001, 0xaaaa5555, 0xfffffffe, 0xffffffff,
    };
    std::mt19937 rng(0x32'4d);
    for (unsigned op = 0; op < 8; ++op) {
        for (auto a : boundary)
            for (auto b : boundary)
                check(dut, op, a, b);
        for (unsigned i = 0; i < 4096; ++i) {
            const auto a = rng();
            const auto b = rng();
            check(dut, op, a, b);
        }
    }
    dut.final();
    std::cout << "PASS Rv32MulDiv 8 operations, 33920 vectors, 34 reset positions\n";
}

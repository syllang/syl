// Physical board for SystemCore. Timing and device behavior follow the V2 runner.
#include "VSystemCore.h"
#include <openssl/sha.h>
#include <array>
#include <charconv>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <stdexcept>
#include <vector>

using u64 = uint64_t;
using Clock = std::chrono::steady_clock;
using Path = std::filesystem::path;
constexpr u64 base = 0x80000000, size = 64 << 20, block = 65536;
static_assert(__BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__, "little-endian host required");

struct Access {
    u64 addr, data;
    unsigned bytes;
    bool store;
    explicit Access(const VSystemCore &d)
        : addr(d.mem_addr), data(d.mem_store ? d.mem_wdata : 0),
          bytes(1u << d.mem_size), store(d.mem_store) {}
    bool operator==(const Access &a) const {
        return addr == a.addr && data == a.data && bytes == a.bytes && store == a.store;
    }
    bool dram() const { return addr >= base && addr <= base + size - bytes; }
};

struct Board {
    std::vector<uint8_t> ram, uart;
    u64 compare = UINT64_MAX;
    unsigned shutdown = 0;
    bool finished = false;

    explicit Board(const Path &dir) : ram(size) {
        auto load = [&](const char *name, u64 addr, u64 limit) {
            std::ifstream src(dir / name, std::ios::binary | std::ios::ate);
            auto length = src.tellg();
            if (length <= 0 || u64(length) > limit - addr ||
                !src.seekg(0).read(reinterpret_cast<char*>(&ram.at(addr - base)), length))
                throw std::runtime_error(std::string("cannot map ") + name);
        };
        load("firmware.bin", base, 0x80200000);
        load("Image", 0x80200000, 0x81e00000);
        load("board.dtb", 0x81e00000, 0x82000000);
        load("rootfs.cpio", 0x82000000, base + size);
    }

    bool read(const Access &a, u64 ticks, u64 &value) const {
        value = 0;
        if (a.addr & (a.bytes - 1)) return false;
        if (a.dram()) {
            if (!a.store) std::memcpy(&value, &ram[a.addr - base], a.bytes);
        } else if (a.addr == 0x2004000 && a.bytes == 8) value = compare;
        else if (a.addr == 0x200bff8 && a.bytes == 8 && !a.store) value = ticks;
        else if (a.addr == 0x10000005 && a.bytes == 1 && !a.store) value = 0x60;
        else return a.store && ((a.addr == 0x10000000 && a.bytes == 1) ||
                                (a.addr == 0x100000 && a.bytes == 4));
        return true;
    }

    void write(const Access &a) {
        if (a.dram()) std::memcpy(&ram[a.addr - base], &a.data, a.bytes);
        else if (a.addr == 0x2004000) compare = a.data;
        else if (a.addr == 0x10000000) uart.push_back(a.data & 255);
        else {
            shutdown = unsigned(a.data);
            finished = true;
        }
    }
};

static std::ofstream output(const Path &file) {
    std::ofstream stream(file, std::ios::binary);
    stream.exceptions(std::ios::failbit | std::ios::badbit);
    return stream;
}

struct Trace {
    u64 start, end, checksum = 0, first = 0;
    std::vector<u64> words;
    std::ofstream chunks, traps, events, raw;

    Trace(const Path &out, bool detail, u64 start, u64 end) : start(start), end(end) {
        if (detail) {
            chunks = output(out / "chunks.txt");
            traps = output(out / "traps.bin");
            events = output(out / "events.bin");
            raw = output(out / "raw.bin");
        }
    }

    template<bool detail, size_t N>
    void record(const u64 (&row)[N], bool selected = false) {
        for (u64 word : row) checksum = ((checksum << 7) | (checksum >> 57)) ^ word;
        checksum *= 0x9e3779b97f4a7c15ULL;
        if constexpr (detail) {
            words.insert(words.end(), row, row + N);
            auto bytes = reinterpret_cast<const char*>(row);
            if (selected) events.write(bytes, sizeof(row));
            if (row[1] == 3) traps.write(bytes, sizeof(row));
            if (start <= row[0] && row[0] < end) raw.write(bytes, sizeof(row));
        }
    }

    void flush(u64 cycle) {
        if (cycle == first) return;
        unsigned char digest[SHA256_DIGEST_LENGTH];
        if (!SHA256(reinterpret_cast<const unsigned char*>(words.data()),
                    words.size() * sizeof(u64), digest))
            throw std::runtime_error("chunk SHA256 failed");
        chunks << std::dec << first << ' ' << cycle << ' ' << std::hex << std::setfill('0');
        for (auto byte : digest) chunks << std::setw(2) << unsigned(byte);
        chunks << '\n';
        words.clear();
        first = cycle;
    }
};

static u64 nanos(Clock::time_point since) {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - since).count();
}

template<bool detail>
static u64 run(const Path &images, const Path &out, u64 limit, u64 start, u64 end,
               bool warmup, u64 warmup_ns) {
    Board b(images);
    Trace trace(out, detail, start, end);
    VerilatedContext context;
    context.threads(1);
    context.randReset(0);
    VSystemCore d(&context);
    d.boot = base;
    d.mem_ready = 1;
    d.mem_retry = d.mem_error = 0;
    d.mem_rdata = 0;
    u64 retired = 0, traps = 0, bus = 0, writes = 0, cycle = 0, first_ns = 0;
    u64 ticks = 0, irq = 0;
    unsigned seen = 0;
    const auto begin = Clock::now();
    for (; cycle < limit && !b.finished; ++cycle) {
        d.clk = 0;
        d.rst = cycle < 4;
        d.ticks = cycle / 10;
        d.irq = d.ticks >= b.compare ? 128 : 0;
        if (!cycle || d.ticks != ticks || d.irq != irq) {
            ticks = d.ticks;
            irq = d.irq;
            trace.record<detail>({cycle, 4, ticks, irq});
        }
        d.eval();
        if (!d.rst && d.mem_valid) {
            const Access a(d);
            u64 value;
            d.mem_error = !b.read(a, d.ticks, value);
            d.mem_rdata = value;
            d.eval();
            if (!d.mem_valid || !(Access(d) == a))
                throw std::runtime_error("request changed at cycle " + std::to_string(cycle));
            ++bus;
            trace.record<detail>({cycle, 1, a.addr, a.bytes, a.store, a.data, value, d.mem_error},
                                 !a.dram() || d.mem_error);
            if (!d.mem_error && a.store) {
                b.write(a);
                ++writes;
            }
        }
        if (!d.rst && d.retire) {
            ++retired;
            trace.record<detail>({cycle, 2, d.pc, d.mode, d.insn, d.rd, d.data},
                                 !(seen & (1u << d.mode)) || retired % 1000000 == 0);
            seen |= 1u << d.mode;
        }
        if (!d.rst && d.trap) {
            ++traps;
            trace.record<detail>({cycle, 3, d.pc, d.mode, d.reason, d.target,
                                  d.badaddr, d.satp, d.status}, true);
        }
        d.clk = 1;
        d.eval();
        if (!cycle) first_ns = nanos(begin);
        if constexpr (detail) {
            if ((cycle + 1) % block == 0) trace.flush(cycle + 1);
        }
    }
    const u64 hot_ns = nanos(begin);
    const u64 pc = d.pc;
    d.final();
    if (warmup) {
        if (b.finished && b.shutdown != 0x5555) throw std::runtime_error("warmup shutdown");
        return hot_ns;
    }
    if constexpr (detail) {
        trace.flush(cycle);
        trace.chunks.close();
        trace.traps.close();
        trace.events.close();
        trace.raw.close();
    }
    auto uart = output(out / "uart.bin");
    if (!b.uart.empty()) uart.write(reinterpret_cast<const char*>(b.uart.data()), b.uart.size());
    uart.close();
    auto json = output(out / "summary.json");
    json << std::boolalpha << R"({"engine":"verilator","threads":1,"assertions":true,"init":"zero")"
         << R"(,"cache":)" << bool(SIM_CACHE) << R"(,"mode":")" << (detail ? "detail" : "hot")
         << R"(","cycles":)" << cycle << R"(,"retired":)" << retired << R"(,"traps":)" << traps
         << R"(,"bus":)" << bus << R"(,"writes":)" << writes << R"(,"pc":)" << pc
         << R"(,"shutdown":)" << b.shutdown << R"(,"finished":)" << b.finished
         << R"(,"compare":)" << b.compare << R"(,"checksum":)" << trace.checksum
         << R"(,"raw_start":)" << start << R"(,"raw_end":)" << end
         << R"(,"restart":)" << bool(warmup_ns) << R"(,"warmup_ns":)" << (warmup_ns ? std::to_string(warmup_ns) : "null")
         << R"(,"first_ns":)" << first_ns << R"(,"hot_ns":)" << hot_ns << "}\n";
    json.close();
    if (b.finished && b.shutdown != 0x5555) throw std::runtime_error("bad shutdown");
    return hot_ns;
}

static u64 number(const char *text) {
    u64 value;
    const auto end = text + std::strlen(text);
    auto result = std::from_chars(text, end, value);
    if (result.ec != std::errc{} || result.ptr != end) throw std::runtime_error("bad cycle");
    return value;
}

int main(int argc, char **argv) try {
    if (argc != 5 && argc != 7)
        throw std::runtime_error("expected IMAGES OUT LIMIT detail|hot [RAW_START RAW_END]");
    const Path out(argv[2]);
    const u64 limit = number(argv[3]);
    const std::string mode(argv[4]);
    const u64 start = argc == 7 ? number(argv[5]) : 0, end = argc == 7 ? number(argv[6]) : 0;
    const char *env = std::getenv("SYL_BOARD_RESTART");
    const bool restart = env && std::string(env) == "1";
    if (!limit || (mode != "detail" && mode != "hot") || (restart && mode != "hot") ||
        (argc == 7 && (mode != "detail" || start >= end)))
        throw std::runtime_error("invalid mode, limit or range");
    std::filesystem::create_directories(out);
    const u64 warm = restart ? run<false>(argv[1], out, limit, 0, 0, true, 0) : 0;
    (mode == "detail" ? run<true> : run<false>)(argv[1], out, limit, start, end, false, warm);
    return 0;
} catch (const std::exception &e) {
    std::cerr << e.what() << '\n';
    return 1;
}

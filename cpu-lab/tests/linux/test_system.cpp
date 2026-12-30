// Physical memory and devices only. No execution, emulation or SBI shortcuts.
#include "VSystemCore.h"
#include <array>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>

using u64 = uint64_t;
constexpr u64 base = 0x80000000;
constexpr u64 size = 64 << 20;
static std::vector<uint8_t> ram(size);

void load(const std::string &file, u64 addr, u64 limit) {
    std::ifstream src(file, std::ios::binary | std::ios::ate);
    auto length = src.tellg();
    if (length <= 0 || u64(length) > limit - addr ||
        !src.seekg(0).read(reinterpret_cast<char*>(&ram.at(addr - base)), length))
        throw std::runtime_error("cannot map " + file);
}

struct Access {
    u64 addr, data;
    unsigned bytes;
    bool store;
    explicit Access(const VSystemCore &d) :
        addr(d.mem_addr), data(d.mem_wdata), bytes(1u << d.mem_size), store(d.mem_store) {}
    bool operator==(const Access &x) const {
        return addr == x.addr && bytes == x.bytes && store == x.store &&
               (!store || data == x.data);
    }
    bool dram() const { return addr >= base && addr <= base + size - bytes; }
};

struct Board {
    u64 compare = UINT64_MAX;
    unsigned shutdown = 0;
    bool finished = false;

    bool read(const Access &a, u64 ticks, u64 &value) {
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
    void commit(const Access &a) {
        if (!a.store) return;
        if (a.dram()) std::memcpy(&ram[a.addr - base], &a.data, a.bytes);
        else if (a.addr == 0x2004000) compare = a.data;
        else if (a.addr == 0x10000000) {
            std::putchar(a.data & 255);
            if ((a.data & 255) == 10) std::fflush(stdout);
        } else {
            shutdown = unsigned(a.data);
            finished = true;
        }
    }
};

struct Step {
    u64 cycle, pc, data;
    unsigned insn, rd, mode;
    void dump(std::ostream &out) const {
        out << std::dec << cycle << " retire mode=" << mode << std::hex << " pc=" << pc
            << " insn=" << insn << " rd=" << rd << " data=" << data << '\n';
    }
};

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    const std::string dir = std::string(argv[1]) + "/";
    const u64 limit = std::stoull(argv[2]);
    load(dir + "firmware.bin", base, 0x80200000);
    load(dir + "Image", 0x80200000, 0x81e00000);
    load(dir + "board.dtb", 0x81e00000, 0x82000000);
    load(dir + "rootfs.cpio", 0x82000000, base + size);

    std::ofstream events("events.log");
    events.exceptions(std::ios::failbit | std::ios::badbit);
    Board b;
    VSystemCore d;
    d.boot = base;
    d.mem_ready = 1;
    d.mem_retry = d.mem_error = 0;
    d.mem_rdata = 0;
    u64 retired = 0, traps = 0, cycle = 0;
    std::array<Step, 128> history{};
    unsigned seen = 0;
    for (; cycle < limit && !b.finished; ++cycle) {
        d.clk = 0;
        d.rst = cycle < 4;
        d.ticks = cycle / 10;  // 100 MHz CPU, 10 MHz CLINT
        d.irq = d.ticks >= b.compare ? 128 : 0;
        d.eval();
        if (!d.rst && d.mem_valid) {
            Access a(d);
            u64 value;
            d.mem_error = !b.read(a, d.ticks, value);
            d.mem_rdata = value;
            d.eval();
            if (!d.mem_valid || !(Access(d) == a))
                throw std::runtime_error("request changed after response");
            if (!a.dram() || d.mem_error)
                events << std::dec << cycle << " bus store=" << a.store << " addr=" << std::hex
                       << a.addr << " bytes=" << a.bytes << " data=" << (a.store ? a.data : value)
                       << " err=" << unsigned(d.mem_error) << '\n';
            if (!d.mem_error) b.commit(a);
        }
        if (!d.rst && d.retire) {
            auto &step = history[retired++ % history.size()];
            step = {cycle, d.pc, d.data, d.insn, d.rd, d.mode};
            if (!(seen & (1u << d.mode)) || (retired % 1000000 == 0)) {
                seen |= 1u << d.mode;
                step.dump(events);
                events.flush();
            }
        }
        if (!d.rst && d.trap) {
            events << std::dec << cycle << " trap async=" << unsigned(d.reason >> 63)
                   << " cause=" << std::hex << (d.reason & 63) << " pc=" << d.pc
                   << " mode=" << unsigned(d.mode) << " target=" << d.target
                   << " badaddr=" << d.badaddr << " satp=" << d.satp << " status=" << d.status << '\n';
            if (++traps > 100000) break;
        }
        if (cycle % 10000000 == 0) {
            std::cerr << std::dec << cycle << " cycles " << retired << " retired pc="
                      << std::hex << d.pc << '\n';
            events.flush();
        }
        d.clk = 1;
        d.eval();
    }
    d.final();
    std::ofstream tail("recent.log");
    for (u64 i = retired > history.size() ? retired - history.size() : 0; i < retired; ++i)
        history[i % history.size()].dump(tail);
    events << std::dec << cycle << " cycles retired=" << retired << " traps=" << traps
           << " pc=" << std::hex << d.pc << " shutdown=" << b.shutdown << '\n';
    return b.finished && b.shutdown == 0x5555 ? 0 : 1;
}

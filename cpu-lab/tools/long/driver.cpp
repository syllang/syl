// Compiled together with the actual sylc build. Run from the image directory.
#include "reference.hpp"
#include "verilated_vcd_c.h"
#include "ports.hpp"
#include <chrono>
#include <fstream>
#include <iostream>
#include <random>
#include <vector>

using Clock = std::chrono::steady_clock;

// Linux ru_maxrss can retain the caller's high-water mark across exec.
// VmHWM belongs to the memory map of this simulation executable.
static uint64_t peak_kib() {
    std::ifstream status("/proc/self/status");
    std::string line;
    while (std::getline(status, line)) {
        if (line.compare(0, 6, "VmHWM:") == 0) return std::stoull(line.substr(6));
    }
    throw std::runtime_error("Linux /proc/self/status VmHWM unavailable");
}
struct Retirement {
    Word tag, pc, insn, next, rd, data;
};

struct Scoreboard {
    std::vector<Word> image, tags;
    size_t sent = 0, order = 0;
    uint64_t cycle = 0, last = 0, pairs = 0, doubles = 0, stalled = 0;
    Reference model;
    bool ok = true;
    std::string fault;
    std::ofstream events, ledger;
    uint64_t previous = 0;
    void write_le(Word x, int bytes) {
        for (int i = 0; i < bytes; ++i) ledger.put(char(x >> (8*i)));
    }

    void check(const char *field, uint64_t expected, uint64_t actual, Word tag = UINT32_MAX) {
        if (expected == actual || !ok) return;
        ok = false;
        std::ofstream("first.json") << "{\"cycle\":" << cycle << ",\"order\":" << order
            << ",\"token\":" << tag << ",\"field\":\"" << field
            << "\",\"expected\":" << expected << ",\"actual\":" << actual
            << ",\"accepted\":" << sent << ",\"unmatched\":" << image.size()-order
            << ",\"drained\":false}\n";
    }

    void accept(Word tag) {
        check("input-valid", 1, sent < image.size(), tag);
        if (!ok) return;
#ifdef SHORT_TAG
        check("dispatch-token", sent % 8, tag, tag);
#else
        check("dispatch-token", sent, tag, tag);
#endif
        tags.push_back(tag);
        ++sent;
    }

    void commit(Retirement v) {
        if (!ok) return;
        if (fault == "drop-tail" && order + 1 == image.size()) return;
        if (fault == "flip" && order == 2) v.data ^= 1;
        // Gap fits the watchdog. Zero identifies second retirement on an edge.
        write_le(cycle - previous, 2);
        write_le(v.tag, 4);
        write_le(v.data, 4);
        previous = cycle;
        if (events.is_open())
            events << cycle << ' ' << order << ' ' << v.tag << ' ' << v.pc << ' '
                   << v.insn << ' ' << v.next << ' ' << v.rd << ' ' << v.data << '\n';
        check("extra", 1, order < sent, v.tag);
        if (!ok) return;
        auto expected = model.step(image[order]);
        check("token", tags[order], v.tag, v.tag);
        check("pc", 4*order, v.pc, v.tag);
        check("insn", image[order], v.insn, v.tag);
        check("next_pc", 4*order+4, v.next, v.tag);
        check("rd", expected.rd, v.rd, v.tag);
        if (expected.rd) check("data", expected.data, v.data, v.tag);
        if (ok) {
            ++order;
            last = cycle;
        }
    }
};

int main(int argc, char **argv) {
    if (argc != 6) return 2;
    Scoreboard s;
    std::ifstream image("image.bin", std::ios::binary);
    char bytes[4];
    while (image.read(bytes,4)) {
        Word w = 0;
        for (unsigned j=0; j<4; ++j) w |= Word(uint8_t(bytes[j])) << (8*j);
        s.image.push_back(w);
    }
    if (!image.eof() || image.gcount() || s.image.empty()) return 2;
    const size_t n = s.image.size();
    s.tags.reserve(n);
    s.ledger.exceptions(std::ios::badbit | std::ios::failbit);
    s.ledger.open("retire.bin", std::ios::binary);
    std::mt19937 rng(std::stoul(argv[1]));
    bool cross = std::string(argv[2]) == "cross";
    bool replay = std::string(argv[2]) == "replay";
    s.fault = argv[3];
    uint64_t start_wave = std::stoull(argv[4]);
    std::string profile = argv[5];
    bool single = profile == "single" || profile == "v11-single";
    std::fstream tape("inputs.bin", std::ios::binary | (replay ? std::ios::in : std::ios::out));
    std::ofstream samples;
    if (cross || replay) {
        samples.open("ports.txt");
        s.events.open("events.txt");
    }
    VerilatedContext context;
    context.threads(1);
    context.traceEverOn(replay);
    Dut d(&context);
    VerilatedVcdC wave;
    if (replay) {
        d.trace(&wave, 99);
        wave.open("window.vcd");
    }
    auto tick = [&](bool high) {
        d.clk = high;
        d.eval();
        if (replay && s.cycle >= start_wave) wave.dump(context.time());
        context.timeInc(1);
    };
    auto start = Clock::now();
    unsigned quiet = 0;
    for (; s.ok && quiet < 64; ++s.cycle) {
        bool reset = !s.cycle;
        auto i = s.sent;
        bool v0 = !reset && i < n, v1 = !reset && i+1 < n;
        // Low six bits record external decisions. High two record the cursor delta.
        int record = replay ? tape.get() : 0;
        if (record < 0) return 3;
        int flags = record & 63;
        if (!replay && !reset && s.order < n)
            for (int bit=0; bit<6; ++bit)
                if ((rng() & 7) == 0) flags |= 1 << bit;
        if (flags & 1) ++s.stalled;
        d.rst = reset;
        d.pc0 = 4*i;
        d.pc1 = 4*i+4;
        d.insn0 = v0 ? s.image[i] : 0;
        d.insn1 = v1 ? s.image[i+1] : 0;
        d.cmd_ready0 = !(flags & 4);
        d.respond0 = !(flags & 8);
        d.cmd_ready1 = !(flags & 16);
        d.respond1 = !(flags & 32);
        d.local_reset0 = d.local_reset1 = 0;
#ifdef OOO
        d.valid0 = v0;
        d.valid1 = v1;
        d.advance = !(flags & 1);
#ifdef P_HOST
        d.cmd_ready = 1;
        d.rsp_valid = d.rsp_err = d.rsp_data = 0;
#endif
#else
        d.v0 = v0;
        d.v1 = v1;
        d.freeze = flags & 1;
        d.wb_ready = !(flags & 2);
        d.flush = 0;
#ifdef V11_HOST
        d.cmd_ready = 1;
        d.rsp_valid = d.rsp_err = d.rsp_id = d.rsp_data = 0;
#endif
#endif
        tick(false);
        bool log = cross || (replay && s.cycle >= start_wave);
        if (log) sample(samples,d,true);
        if (!reset) {
            if (s.order == n) ++quiet;
#ifdef OOO
            bool a = d.ready0 && v0, b = d.ready1 && v1;
            s.check("redirect", 0, d.redirect);
#ifdef P_HOST
            s.check("trap", 0, d.trap, d.tag0);
            s.check("unexpected-memory", 0, d.cmd_valid || d.store0 || d.consumed, d.tag0);
#endif
            s.check("dispatch-prefix", 0, b && !a);
            s.check("commit-prefix", 0, d.commit1 && !d.commit0);
            if (d.commit0)
                s.commit({d.tag0,d.retire_pc0,d.retire_insn0,d.next_pc0,d.rd0,d.data0});
            if (d.commit1) {
                ++s.doubles;
                s.commit({d.tag1,d.retire_pc1,d.retire_insn1,d.next_pc1,d.rd1,d.data1});
            }
            if (a) s.accept(d.token0);
            if (b) s.accept(d.token1);
#else
            bool a = d.take0, b = d.take1;
            s.check("trap", 0, d.trap, d.token);
            s.check("dispatch-prefix", 0, b && (!a || single));
#ifdef V11_HOST
            s.check("redirect", 0, d.redirect, d.token);
            s.check("unexpected-memory", 0, d.cmd_valid, d.token);
            Word next = d.next_pc;
#else
            Word next = d.pc + 4u;
#endif
            if (d.retire) s.commit({d.token,d.pc,d.insn,next,d.rd,d.data});
            if (a) s.accept(d.tag0);
            if (b) s.accept(d.tag1);
#endif
            if (b) ++s.pairs;
            if (s.cycle - s.last > 512)
                s.check(s.order+1 == n ? "tail-timeout" : "idle-timeout", n, s.order,
                        s.order < s.sent ? s.tags[s.order] : UINT32_MAX);
        }
        if (replay) s.check("input-cursor", record >> 6, s.sent-i);
        else tape.put(char(flags | ((s.sent-i) << 6)));
        tick(true);
        if (log) sample(samples,d,false);
    }
    d.final();
    if (replay) wave.close();
    tape.flush();
    s.ledger.close();
    if (!tape || (replay && tape.peek()!=EOF)) return 3;
    s.check("accepted", n, s.sent);
    s.check("retired", n, s.order);
#ifdef OOO
    s.check("empty", 1, d.empty);
#elif defined(V11_HOST)
    s.check("reservations", 0, d.reserved);
#endif
    s.check("count0", s.model.cfu[0], d.count0);
    s.check("count1", s.model.cfu[1], d.count1);
    if (!s.ok) return 1;
    auto secs = std::chrono::duration<double>(Clock::now()-start).count();
    std::cout << "{\"cycles\":" << s.cycle << ",\"retired\":" << s.order
              << ",\"double_accept\":" << s.pairs << ",\"double_retire\":" << s.doubles
              << ",\"frozen\":" << s.stalled << ",\"seconds\":" << secs
              << ",\"cycles_per_second\":" << s.cycle/secs
              << ",\"retired_per_second\":" << s.order/secs
              << ",\"peak_rss_kib\":" << peak_kib()
              << ",\"drained\":true,\"unmatched\":0}\n";
}

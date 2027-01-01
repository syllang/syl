// Reference arithmetic is Berkeley SoftFloat 3e with after-rounding tininess.
// The driver accesses only the external FpUnit ports, including f0.
#include "VFpUnit.h"
#include <cstdio>
#include <cstdlib>
#include <random>
#include <vector>
extern "C" {
#include "softfloat.h"
}

using U = uint64_t;
constexpr U box = 0xffffffff00000000ULL;
constexpr U mask = XLEN == 64 ? ~U(0) : 0xffffffff;
static VFpUnit dut;
static std::mt19937_64 rng;
static unsigned checked, mismatches, seen;

static void tick() {
  dut.clk = 1;
  dut.eval();
  dut.clk = 0;
  dut.eval();
}

static void require(bool test, const char *message) {
  if (!test) {
    std::fprintf(stderr, "insn=%08x %s\n", dut.insn, message);
    std::exit(1);
  }
}

static void load(unsigned rd, U word, bool dbl, bool commit = true) {
  dut.insn = 0x07 | (rd << 7) | ((dbl ? 3 : 2) << 12);
  dut.load_data = word;
  dut.commit = commit;
  dut.eval();
  require(dut.legal && dut.load && dut.write_f && !dut.write_x && !dut.store &&
              !dut.flags && dut.fp_data == (dbl ? word : word | box),
          "load");
  tick();
}

static void check_store(unsigned rs, U word, bool dbl) {
  dut.insn = 0x27 | (rs << 20) | ((dbl ? 3 : 2) << 12);
  dut.eval();
  require(dut.legal && dut.store && !dut.write_f && !dut.write_x && !dut.load &&
              !dut.flags && dut.store_data == (dbl ? word : uint32_t(word)),
          "store");
}

static void illegal(unsigned insn, unsigned frm = 0) {
  dut.insn = insn;
  dut.frm = frm;
  dut.commit = 1;
  dut.eval();
  require(!dut.legal && !dut.write_f && !dut.write_x && !dut.load &&
              !dut.store && !dut.flags,
          "accepted illegal instruction");
  tick();
}

static U sext32(U value) { return int32_t(value); }

static void expect(unsigned insn, bool integer, U answer, unsigned flags) {
  dut.insn = insn;
  dut.commit = 0;
  dut.eval();
  U actual = integer ? dut.result : dut.fp_data;
  if (integer)
    answer &= mask;
  if (!dut.legal || dut.write_f == integer || dut.write_x != integer ||
      actual != answer || flags != dut.flags || dut.load || dut.store) {
    std::fprintf(stderr,
                 "case %u insn=%08x frm=%d x=%016llx expected=%016llx/%02x "
                 "actual=%016llx/%02x legal=%d\n",
                 checked, insn, dut.frm, (unsigned long long)dut.xdata,
                 (unsigned long long)answer, flags, (unsigned long long)actual,
                 dut.flags, dut.legal);
    if (++mismatches >= 20)
      std::exit(1);
  }
  seen |= flags;
  checked++;
}

template <bool D> void exercise(unsigned n) {
  constexpr U sign = U(1) << (D ? 63 : 31);
  constexpr U one = D ? 0x3ff0000000000000ULL : 0x3f800000;
  constexpr U inf = D ? 0x7ff0000000000000ULL : 0x7f800000;
  constexpr U normal = U(1) << (D ? 52 : 23);
  constexpr U quiet = inf | (normal >> 1);
  constexpr U half = one - normal;
  constexpr U prefix = D ? 0 : box;
  constexpr unsigned base = (D << 25) | (1 << 15) | (4 << 7);
  constexpr unsigned op = base | 0x53;
  constexpr unsigned pair = op | (2 << 20);
  constexpr unsigned fma = base | (2 << 20) | (3 << 27);
  std::vector<U> corners = {
      0,
      sign,
      1,
      sign | 1,
      one,
      sign | one,
      normal - 1,
      normal,
      normal + 1,
      normal * 2 - 1,
      half,
      one + 1,
      one - 1,
      inf - 1,
      sign | (inf - 1),
      inf,
      inf | sign,
      quiet,
      quiet | sign,
      quiet + 1,
      inf + 1,
      (inf + 1) | sign,
      inf - 2,
      one + normal * 31,
      one + normal * 32,
      one + normal * 63,
      one + normal * 64,
      (one + normal * 31) | sign,
      (one + normal * 63) | sign,
      one - normal * (D ? 53 : 24),
  };
  auto sample = [&]() {
    return (rng() & 3) ? rng() & ~prefix : corners[rng() % corners.size()];
  };
  unsigned initial = checked;
  for (unsigned i = 0; i < n; ++i) {
    U x = i < corners.size() ? corners[i] : sample();
    U y = sample(), z = sample();
    // Deliberate invalids, over/underflow, exact cancellation and midpoint
    // cases.
    switch (i % 32) {
    case 0:
      x = 0;
      y = inf;
      z = quiet;
      break;
    case 1:
      x = one;
      y = 0;
      break;
    case 2:
      x = inf - 1;
      y = one + normal;
      break;
    case 3:
      x = 1;
      y = half;
      break;
    case 4:
      x = one;
      y = one - normal * (D ? 53 : 24);
      break;
    case 5:
      x = normal;
      y = one - 1;
      break;
    case 6:
      x = one + 1;
      y = one - 1;
      z = one | sign;
      break;
    case 7:
      x = inf;
      y = inf;
      z = inf | sign;
      break;
    case 8:
      x = sign;
      y = 0;
      z = sign;
      break;
    case 9:
      x = 1;
      y = 1;
      z = 1;
      break;
    case 10:
      x = inf + 1;
      y = one;
      break;
    case 11:
      x = quiet;
      y = one;
      break;
    case 12:
      x = sign | one;
      y = one;
      break;
    case 13:
      x = inf - 1;
      y = inf - 1;
      z = normal;
      break;
    case 14:
      x = sign | 1;
      y = 1;
      z = 0;
      break;
    case 15:
      x = normal - 1;
      y = normal;
      break;
    }
    load(1, x, D);
    load(2, y, D);
    load(3, z, D);
    dut.xdata = rng() & mask;
    float32_t a{uint32_t(x)}, b{uint32_t(y)};
    float64_t A{x}, B{y};
    auto isnan = [&](U v) { return (v & ~sign) > inf; };
    auto snan = [&](U v) { return isnan(v) && !(v & (normal >> 1)); };
    bool nan = isnan(x) || isnan(y);
    bool signaling = snan(x) || snan(y);
    for (unsigned mode = 0; mode < 5; ++mode) {
      softfloat_roundingMode = mode;
      dut.frm = i % 2 ? mode : 7;
      unsigned r = (i % 2 ? 7 : mode) << 12;
      auto fp = [&](unsigned insn, U value) {
        expect(insn | r, false, value | prefix, softfloat_exceptionFlags);
        softfloat_exceptionFlags = 0;
      };
      softfloat_exceptionFlags = 0;
      fp(pair, D ? f64_add(A, B).v : f32_add(a, b).v);
      fp(pair | (1u << 27), D ? f64_sub(A, B).v : f32_sub(a, b).v);
      fp(pair | (2u << 27), D ? f64_mul(A, B).v : f32_mul(a, b).v);
      fp(pair | (3u << 27), D ? f64_div(A, B).v : f32_div(a, b).v);
      fp(op | (11u << 27), D ? f64_sqrt(A).v : f32_sqrt(a).v);
      for (unsigned j = 0; j < 4; ++j) {
        U p = x ^ ((j & 2) ? sign : 0), q = z ^ ((j & 1) ? sign : 0);
        fp(fma | 0x43 | (j << 2),
           D ? f64_mulAdd({p}, B, {q}).v
             : f32_mulAdd({uint32_t(p)}, b, {uint32_t(q)}).v);
      }
      if (HAS_D) {
        U converted = D ? f64_to_f32(A).v | box : f32_to_f64(a).v;
        expect((op ^ (1u << 25)) | (8u << 27) | (D << 20) | r, false, converted,
               softfloat_exceptionFlags);
        softfloat_exceptionFlags = 0;
      }
      for (unsigned t = 0; t < (XLEN == 64 ? 4 : 2); ++t) {
        U val = dut.xdata;
        U out, rev;
        switch (t) {
        case 0:
          out = D ? i32_to_f64(int32_t(val)).v : i32_to_f32(int32_t(val)).v;
          break;
        case 1:
          out = D ? ui32_to_f64(uint32_t(val)).v : ui32_to_f32(uint32_t(val)).v;
          break;
        case 2:
          out = D ? i64_to_f64(int64_t(val)).v : i64_to_f32(int64_t(val)).v;
          break;
        default:
          out = D ? ui64_to_f64(val).v : ui64_to_f32(val).v;
          break;
        }
        fp(op | (26u << 27) | (t << 20), out);
        switch (t) {
        case 0:
          rev = D ? f64_to_i32(A, mode, true) : f32_to_i32(a, mode, true);
          break;
        case 1:
          rev = D ? f64_to_ui32(A, mode, true) : f32_to_ui32(a, mode, true);
          break;
        case 2:
          rev = D ? f64_to_i64(A, mode, true) : f32_to_i64(a, mode, true);
          break;
        default:
          rev = D ? f64_to_ui64(A, mode, true) : f32_to_ui64(a, mode, true);
          break;
        }
        // ARM defaultNaN returns 0 for NaN-to-integer. RISC-V clips high.
        const U upper[] = {INT32_MAX, UINT32_MAX, INT64_MAX, UINT64_MAX};
        if (isnan(x))
          rev = upper[t];
        expect(op | (24u << 27) | (t << 20) | r, true,
               t < 2 ? sext32(rev) : rev, softfloat_exceptionFlags);
        softfloat_exceptionFlags = 0;
      }
    }
    bool eq = D ? f64_eq(A, B) : f32_eq(a, b);
    bool lt = D ? f64_lt(A, B) : f32_lt(a, b);
    bool le = D ? f64_le(A, B) : f32_le(a, b);
    expect(pair | (20u << 27), true, le, nan ? 16 : 0);
    expect(pair | (20u << 27) | 4096, true, lt, nan ? 16 : 0);
    expect(pair | (20u << 27) | 8192, true, eq, signaling ? 16 : 0);
    bool earlier = lt || (eq && (x & sign));
    for (unsigned j = 0; j < 2; ++j) {
      U chosen = isnan(x)               ? (isnan(y) ? quiet : y)
                 : isnan(y)             ? x
                 : (earlier != bool(j)) ? x
                                        : y;
      expect(pair | (5u << 27) | (j << 12), false, chosen | prefix,
             signaling ? 16 : 0);
    }
    for (unsigned j = 0; j < 3; ++j) {
      U dest = j == 0 ? y : j == 1 ? ~y : x ^ y;
      expect(pair | (4u << 27) | (j << 12), false,
             prefix | (x & ~sign) | (dest & sign), 0);
    }
    U mag = x & ~sign;
    unsigned rank = mag == inf ? 3 : mag >= normal ? 2 : mag ? 1 : 0;
    unsigned category = isnan(x)   ? (snan(x) ? 8 : 9)
                        : x & sign ? 3 - rank
                                   : 4 + rank;
    expect(op | (28u << 27) | 4096, true, 1u << category, 0);
    expect(op | (28u << 27), true, D ? x : sext32(x), 0);
    expect(op | (30u << 27), false, prefix | dut.xdata, 0);
    if (mismatches) {
      std::fprintf(stderr, "inputs %016llx %016llx %016llx\n",
                   (unsigned long long)x, (unsigned long long)y,
                   (unsigned long long)z);
      std::exit(1);
    }
  }
  std::printf("RV%d %s %u comparisons\n", XLEN, D ? "D" : "F",
              checked - initial);
}

int main(int argc, char **argv) {
  if (argc != 3)
    return 2;
  rng.seed(std::stoull(argv[2]));
  softfloat_detectTininess = softfloat_tininess_afterRounding;
  dut.rst = 1;
  tick();
  dut.rst = 0;
  for (unsigned i = 0; i < 32; ++i)
    load(i, i + 1, HAS_D);
  for (unsigned i = 0; i < 32; ++i) {
    load(i, 42, HAS_D, false);
    check_store(i, i + 1, HAS_D);
  }
  illegal(0x5053);
  illegal(0x6053);
  illegal(0x7053, 5);
  illegal(0x7053, 7);
  illegal(0x04000053);
  illegal(0x58100053);
  illegal(0x40100053 | (1u << 25));
  if (!HAS_D) {
    illegal(0x3007);
    illegal(0x3027);
    illegal(0x02000053);
    illegal(0x40100053);
  }
  if (XLEN == 32) {
    illegal(0xc0200053);
    illegal(0xd0300053);
  }
  check_store(0, 1, HAS_D);
  if (HAS_D) {
    load(1, 0x1234567880000000ULL, true);
    expect(0xe0008053, true, sext32(0x80000000), 0);
    expect(0xe0009053, true, 512, 0);
    expect(0x00008053, false, box | 0x7fc00000, 0);
    check_store(1, 0x80000000, false);
  }
  exercise<false>(std::stoul(argv[1]));
  if (HAS_D)
    exercise<true>(std::stoul(argv[1]));
  require(seen == 31, "incomplete flag coverage");
  dut.final();
}

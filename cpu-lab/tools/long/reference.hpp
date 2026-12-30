// Independent sequential interpreter for straight-line images. No host pipeline timing.
#pragma once
#include <cstdint>
#include <stdexcept>
using Word = uint32_t;

struct Write {
    Word rd, data;
};

struct Reference {
    Word r[32]{};
    Word cfu[2]{};

    static Word add4(Word a, Word b) {
        Word sum = 0;
        for (int shift = 0; shift < 32; shift += 8)
            sum |= (((a >> shift) + (b >> shift)) & 255u) << shift;
        return sum;
    }

    static Word sign12(Word x) { return ((x & 4095) ^ 2048u) - 2048u; }

    Write step(Word w) {
        Word value;
#ifdef OOO
        Word rd = w & 31, a = r[w >> 5 & 31], b = r[w >> 10 & 31];
        if ((w >> 22) == (0x02800000 >> 22))
            value = a + sign12(w >> 10);
        else switch (w & 0xffff8000) {
        case 0x00100000: value = a + b; break;
        case 0x001c0000: value = a * b; break;
        case 0xfc000000: value = add4(a,b); break;
        case 0xfc008000: value = b ? a / b : UINT32_MAX; break;
        case 0xfc010000: value = a + b + ++cfu[0]; break;
        case 0xfc018000: value = a + b + ++cfu[1]; break;
        default: throw std::runtime_error("unsupported LA32R word");
        }
#else
        Word rd = w >> 7 & 31, a = r[w >> 15 & 31], b = r[w >> 20 & 31];
        if ((w & 0x707f) == 0x13)
            value = a + sign12(w >> 20);
        else switch (w & 0xfe00707f) {
        case 0x33: value = a + b; break;
        case 0x40000033: value = a - b; break;
        case 0x02000033: value = a * b; break;
        case 0x0b: value = add4(a,b); break;
        case 0x100b: value = b ? a / b : UINT32_MAX; break;
        case 0x200b: value = a + b + ++cfu[0]; break;
        case 0x0200200b: value = a + b + ++cfu[1]; break;
        default: throw std::runtime_error("unsupported RV32 word");
        }
#endif
        if (rd) r[rd] = value;
        return {rd, r[rd]};
    }
};

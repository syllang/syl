"""Instruction-level supervisor oracle. UART is always ready here.
The core under test must actually poll status on a clocked serial link.
"""
from hashlib import sha256
from struct import pack, unpack_from, iter_unpack

DIGEST = "ea7a20d177d3fbfb80f3827fed66d9a852840acff187a537753ec0fe1661fc74"
BASE = 0x80000000
UART = 0xBFD003F8
ENTRY = 0x80100000
DATA = 0x80500000
INIT = b"MONITOR for Loongarch32 - initialized."


def words(*values):
    return pack(f"<{len(values)}I", *values)


def transcript():
    # addi.w r4,r0,-7; addi.w r5,r0,19; mul.w r6,r4,r5; lu12i.w r7,DATA>>12
    # st.w r6,r7,0; st.b r5,r7,1; jirl r0,r1,0
    code = words(0x02BFE404, 0x02804C05, 0x001C1486, 0x1500A007,
                 0x298000E6, 0x290004E5, 0x4C000020)
    regs = [0] * 31
    regs[0] = 0x800023B0
    regs[2] = regs[21] = 0x807F0000
    regs[3:7] = [0xFFFFFFF9, 19, 0xFFFFFF7B, DATA]
    regs[20] = ENTRY
    return [
        (b"", INIT),
        (b"?" + b"A" + words(ENTRY, len(code)) + code, b""),
        (b"D" + words(ENTRY, len(code)), code),
        (b"G" + words(ENTRY), b"\x06\x07"),
        (b"R", words(*regs)),
        (b"D" + words(DATA, 4), words(0xFFFF137B)),
    ]


def sx(x, width):
    x &= (1 << width) - 1
    return x - ((x >> (width - 1)) << width)


def simulate(kernel, host, expected):
    mem = bytearray(8 << 20)
    mem[:len(kernel)] = kernel
    pc = BASE
    r = [0] * 32
    pos = 0
    output = bytearray()
    for _ in range(100000):
        if not BASE <= pc < BASE + len(mem) or pc & 3:
            raise ValueError(f"bad PC {pc:#x}")
        w, = unpack_from("<I", mem, pc - BASE)
        rd, j, k = w & 31, (w >> 5) & 31, (w >> 10) & 31
        op, i, a = w >> 26, w >> 22, w >> 15
        imm = (w >> 10) & 4095
        ea = (r[j] + sx(imm, 12)) & 0xFFFFFFFF
        nxt = pc + 4
        v = None
        if op in (20, 21):
            if op == 21:
                r[1] = nxt
            nxt = pc + 4 * sx(((w & 1023) << 16) | ((w >> 10) & 65535), 26)
        elif op == 19:
            v = nxt
            nxt = r[j] + 4 * sx(w >> 10, 16)
        elif op in (22, 23):
            if (r[j] == r[rd]) == (op == 22):
                nxt = pc + 4 * sx(w >> 10, 16)
        elif w >> 25 in (10, 14):
            v = ((w >> 5) << 12) + (pc if w >> 25 == 14 else 0)
        elif i == 10:
            v = ea
        elif i == 13:
            v = r[j] & imm
        elif i == 14:
            v = r[j] | imm
        elif a == 0x2A:
            v = r[j] | r[k]
        elif a == 0x22:
            v = r[j] - r[k]
        elif a == 0x38:
            v = r[j] * r[k]
        elif a == 0x81:
            v = r[j] << k
        elif a == 0x89:
            v = r[j] >> k
        elif i in (0xA0, 0xA2, 0xA4, 0xA6):
            if ea == UART + 4 and i == 0xA0:
                if pos == len(host) and output == expected:
                    return mem
                v = 3 if pos < len(host) else 1
            elif ea == UART and i == 0xA0:
                v = sx(host[pos], 8)
                pos += 1
            elif ea == UART and i == 0xA4:
                output.append(r[rd] & 255)
                if not expected.startswith(output):
                    raise ValueError(f"unexpected byte {len(output)} {output[-1]:02x}")
            else:
                off = ea - BASE
                size = 4 if i & 2 else 1
                if not 0 <= off <= len(mem) - size or off % size:
                    raise ValueError(f"bad address {ea:#x}")
                if i & 4:
                    mem[off:off+size] = words(r[rd])[:size]
                else:
                    v = int.from_bytes(mem[off:off+size], "little", signed=True)
        else:
            raise ValueError(f"unsupported instruction {w:#x} at {pc:#x}")
        if v is not None and rd:
            r[rd] = v & 0xFFFFFFFF
        pc = nxt & 0xFFFFFFFF
    raise RuntimeError("supervisor failed to reach empty RX poll")


def prepare(binary, out):
    image = binary.read_bytes()
    if sha256(image).hexdigest() != DIGEST:
        raise ValueError("unexpected supervisor SHA-256")
    expected = b""
    host = b""
    plan = []
    for request, reply in transcript():
        plan.extend((len(expected) << 8) | b for b in request)
        host += request
        expected += reply
    memory = simulate(image, host, expected)
    (out / "kernel.hex").write_text("".join(f"{x:08x}\n" for x, in iter_unpack("<I", image)))
    (out / "host.hex").write_text("".join(f"{x:08x}\n" for x in plan))
    (out / "expected.hex").write_text("".join(f"{x:02x}\n" for x in expected))
    return host, expected, memory

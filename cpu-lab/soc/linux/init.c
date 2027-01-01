// Freestanding Linux PID 1. Exercise the syscall, timer and user page paths.
typedef unsigned long word;
static long call(word n, word a, word b, word c, word d) {
    register word a0 asm("a0") = a, a1 asm("a1") = b;
    register word a2 asm("a2") = c, a3 asm("a3") = d, a7 asm("a7") = n;
    asm volatile ("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3), "r"(a7) : "memory");
    return a0;
}

static void finish(int status) __attribute__((noreturn));
static void finish(int status) {
    if (!status)
        call(142, 0xfee1dead, 672274793, 0x4321fedc, 0);  // reboot(POWER_OFF)
    call(93, status ? status : 99, 0, 0, 0);
    __builtin_unreachable();
}

static void print(const char *s, word len) {
    if ((word)call(64, 1, (word)s, len, 0) != len)
        finish(2);
}

static volatile unsigned pages[8192];
void _start(void) {
    if (call(172, 0, 0, 0, 0) != 1)
        finish(1);
    const long delay[2] = {0, 1000000};
    unsigned x = 0x91b5cad3;
    for (int i = 0; i < 8; ++i) {
        for (unsigned j = 0; j < 8192; ++j) {
            x = (x ^ pages[j] ^ j) * 16777619u;
            pages[j] = x;
        }
        if (call(101, (word)delay, 0, 0, 0))
            finish(3);
        char line[] = "SYL round 0 00000000\n";
        line[10] += i;
        for (unsigned j = 0; j < 8; ++j)
            line[19 - j] = "0123456789abcdef"[(x >> (j * 4)) & 15];
        print(line, sizeof(line) - 1);
    }
    print("SYL pid=1 status=0\n", sizeof("SYL pid=1 status=0\n") - 1);
    finish(0);
}

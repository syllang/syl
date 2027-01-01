// Cross-check a non-MMIO, non-trapping trace with a separate LA32R-NEMU.
// The public CPU_state type supplies pc (not part of difftest_regcpy).
#include <isa.h>
#include <difftest.h>
#include <stdio.h>
#include <stdlib.h>

extern void difftest_init(void);
extern void difftest_memcpy(paddr_t addr, void *buf, size_t n, bool to_ref);
extern void difftest_exec(uint64_t n);
extern int difftest_store_commit(uint64_t addr, uint64_t data);

static unsigned char image[4194304];
static uint32_t gpr[32];

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    FILE *bin = fopen(argv[1], "rb");
    FILE *trace = fopen(argv[2], "r");
    if (!trace || !bin) return 2;
    size_t bytes = fread(image, 1, sizeof image, bin);
    if (!bytes || bytes % 4 || fgetc(bin) != EOF || ferror(bin)) return 2;
    fclose(bin);
    difftest_init();
    cpu.pc = 0x80000000u;
    difftest_memcpy(cpu.pc, image, bytes, DIFFTEST_TO_REF);
    char line[256];
    unsigned commits = 0, stores = 0, last_cycle = 0, last_addr = 0, last_data = 0;
    while (fgets(line, sizeof line, trace)) {
        unsigned cycle, pc, rd, value, rob, miss, fault, addr, be;
        if (strncmp(line, "COMMIT ", 7) == 0) {
            if (sscanf(line, "COMMIT %u %x %u %x %u %u %u", &cycle, &pc, &rd, &value,
                       &rob, &miss, &fault) != 7 || fault || rd >= 32) return 2;
            if (pc != cpu.pc) {
                fprintf(stderr, "cycle %u pc rtl=%08x nemu=%08x\n", cycle, pc, cpu.pc);
                return 1;
            }
            difftest_exec(1);
            gpr[rd] = value;
            for (unsigned i = 0; i < 32; ++i) {
                if (cpu.gpr[i]._32 != gpr[i]) {
                    fprintf(stderr, "cycle %u r%u rtl=%08x nemu=%08x\n",
                            cycle, i, gpr[i], cpu.gpr[i]._32);
                    return 1;
                }
            }
            commits++;
        } else if (strncmp(line, "STORE ", 6) == 0) {
            if (sscanf(line, "STORE %u %x %x %x", &cycle, &addr, &be, &value) != 4 || be != 15)
                return 2;
            if (!stores || cycle != last_cycle + 1 || addr != last_addr || value != last_data) {
                if (difftest_store_commit(addr, value)) return 1;
                stores++;
            }
            last_cycle = cycle;
            last_addr = addr;
            last_data = value;
        }
    }
    if (ferror(trace) || !commits || !stores) return 2;
    fclose(trace);
    printf("NEMU %s commits=%u stores=%u next_pc=%08x\n", argv[2], commits, stores, cpu.pc);
    return 0;
}

// The oracle always walks architectural memory, without a TLB, split
// caches, retry state, or a cycle counter. Compare physical traffic separately.
#include "VMmu.h"
#include <cstdint>
#include <iostream>
#include <map>
#include <random>
#include <stdexcept>
#include <tuple>

using u64 = uint64_t;
constexpr u64 ram = 0x80000000, io = 0x10000000;
constexpr unsigned fetch = 0, load = 1, store = 2, sfence = 3, fence_i = 4,
                   amo = 5, probe = 6;
constexpr unsigned V=1, R=2, W=4, X=8, U=16, A=64, D=128;
constexpr unsigned rwx = V|R|W|X|A|D;
constexpr u64 all = ~u64(0);
u64 mask(int bits) { return bits == 64 ? all : (u64(1) << bits) - 1; }

struct Memory {
    std::map<u64, uint8_t> bytes;
    u64 read(u64 addr, unsigned size) const {
        u64 val = 0;
        for (unsigned i=0; i<(1u<<size); ++i) {
            auto it = bytes.find(addr+i);
            if (it != bytes.end()) val |= u64(it->second) << (8*i);
        }
        return val;
    }
    void write(u64 addr, unsigned size, u64 data) {
        for (unsigned i=0; i<(1u<<size); ++i) bytes[addr+i] = data >> (8*i);
    }
};
struct Request {
    unsigned op;
    u64 va;
    unsigned size=2;
    u64 data=0;
    unsigned mode=1;
    bool mxr=false, sum=false;
};
struct Result {
    bool page=false, access=false;
    u64 pa=0, value=0;
};
struct Observation {
    unsigned walks=0, reads=0, writes=0, wb=0;
    bool tlb=false, cache=false;
    Result result;
};
unsigned transactions=0, cycles=0, waits=0, retries=0, faults=0, errors=0, evictions=0;
#define CHECK(expr) do { if (!(expr)) throw std::runtime_error( \
    std::string("transaction ") + std::to_string(transactions) + " line " + \
    std::to_string(__LINE__) + " " #expr); } while (0)

struct System {
    VMmu rtl;
    Memory backing, arch;
    std::mt19937_64 rng{0x5a32'0039};
    bool rv32=false;
    u64 satp=0, deny=all, error=all;
    unsigned force_retries=0;

    void tick() {
        rtl.clk=1; rtl.eval(); rtl.clk=0; rtl.eval(); ++cycles;
    }
    void reset(bool narrow=false) {
        rv32=narrow;
        satp=0; deny=error=all;
        backing={}; arch={};
        rtl.rst=1; rtl.valid=0; tick(); rtl.rst=0;
    }
    void put(u64 addr, unsigned size, u64 value) {
        arch.write(addr,size,value);
        backing.write(addr,size,value);
    }
    Result reference(Request q) {
        Result page{true}, access{false,true};
        if (q.op==sfence || q.op==fence_i) return {};
        u64 pa=q.va;
        if (satp && q.mode!=3) {
            if (!rv32 && (q.va>>38) != ((q.va>>38 & 1) ? mask(26) : 0)) return page;
            int n=rv32?10:9, s=rv32?2:3;
            u64 base=(satp & mask(rv32?22:44)) * 4096;
            for (int level=rv32?1:2; ; --level) {
                if (level<0) return page;
                int bits=12+level*n;
                u64 addr=base+(((q.va>>bits)&mask(n))<<s);
                if (addr==deny) return access;
                u64 p=arch.read(addr,s);
                if (!(p&V) || ((p&W) && !(p&R)) || (p>>54)) return page;
                base=(p>>10)*4096;
                if (!(p&(R|X))) {
                    if (p&(U|A|D)) return page;
                    continue;
                }
                if ((base & mask(bits)) || !(p&A)) return page;
                if ((q.mode==0) && !(p&U)) return page;
                if ((q.mode==1) && (p&U) && (!q.sum || q.op==fetch)) return page;
                if (q.op==fetch && !(p&X)) return page;
                if (q.op==load && !(p&R) && !(q.mxr && (p&X))) return page;
                if (q.op>=store && (p&(W|D))!=(W|D)) return page;
                pa=base+(q.va&mask(bits));
                break;
            }
        }
        if (pa==deny) return access;
        return {false,false,pa,arch.read(pa,q.size)};
    }

    Observation drive(Request q) {
        ++transactions;
        rtl.valid=1; rtl.rv32=rv32; rtl.satp=satp; rtl.op=q.op; rtl.va=q.va;
        rtl.size=q.size; rtl.wdata=q.data; rtl.priv=q.mode; rtl.mxr=q.mxr; rtl.sum=q.sum;
        Observation o;
        bool hold=false;
        std::tuple<u64,u64,unsigned,bool,bool,bool> previous;
        for (int i=0; i<512; ++i) {
            rtl.mem_ready=rtl.mem_retry=rtl.mem_error=0;
            rtl.eval();
            rtl.deny=rtl.check_pa==deny;
            rtl.uncached=(rtl.check_pa>>12)==(io>>12);
            rtl.eval();
            u64 a=rtl.mem_addr, w=rtl.mem_wdata;
            unsigned s=rtl.mem_size;
            bool wr=rtl.mem_store;
            auto payload=std::make_tuple(a,w,s,wr,bool(rtl.ptw),bool(rtl.writeback));
            if (hold) CHECK(rtl.mem_valid && previous==payload);
            hold=false;
            if (rtl.mem_valid) {
                CHECK(!(a & mask(s)));
                CHECK(!rtl.ptw || (!wr && a==rtl.check_pa && s==(rv32?2:3)));
                CHECK(!rtl.writeback || (wr && s==3));
                if ((a>>12)==(io>>12)) CHECK(s==q.size && a==rtl.check_pa);
                rtl.mem_ready=rng()%3!=0;
                if (rtl.mem_ready) {
                    rtl.mem_retry=force_retries || rng()%11==0;
                    if (force_retries) --force_retries;
                    if (rtl.mem_retry) ++retries;
                } else ++waits;
                hold=!rtl.mem_ready || rtl.mem_retry;
                previous=payload;
                rtl.mem_error=!hold && a==error;
                rtl.mem_rdata=backing.read(a,s);
                if (!hold && !rtl.mem_error) {
                    if (wr) {
                        backing.write(a,s,w);
                        ++o.writes;
                    } else ++o.reads;
                    o.wb+=rtl.writeback;
                    evictions+=rtl.writeback;
                    o.walks+=rtl.ptw;
                }
                rtl.eval();
                CHECK(!hold || !rtl.ready);
            }
            o.cache |= rtl.cache_hit;
            o.tlb |= rtl.tlb_hit;
            bool done=rtl.ready;
            CHECK(!rtl.page_fault || (done && !rtl.access_fault));
            CHECK(!rtl.access_fault || done);
            o.result={bool(rtl.page_fault),bool(rtl.access_fault),rtl.check_pa,rtl.rdata};
            tick();
            if (done) {
                rtl.valid=0;
                faults+=o.result.page;
                errors+=o.result.access;
                return o;
            }
        }
        throw std::runtime_error("timeout");
    }

    Observation run(Request q) {
        Result ref=reference(q);
        auto o=drive(q);
        CHECK(o.result.page==ref.page && o.result.access==ref.access);
        if (ref.page || ref.access) {
            CHECK(o.writes==0 && o.reads==o.walks);
        } else if (q.op==fence_i) {
            for (auto [addr,val] : arch.bytes) CHECK(backing.read(addr,0)==val);
            for (auto [addr,val] : backing.bytes) CHECK(arch.read(addr,0)==val);
        } else if (q.op!=sfence) {
            CHECK(o.result.pa==ref.pa);
            if (q.op==store) arch.write(ref.pa,q.size,q.data);
            else if (q.op!=probe) CHECK(o.result.value==ref.value);
            else CHECK(o.writes==0 && o.reads==o.walks);
        }
        return o;
    }

    // Build a path to a chosen leaf, returning the final PTE address.
    u64 map_page(u64 va, u64 pa, u64 flags, int leaf=0) {
        u64 root=0x80010;
        satp=(rv32?1ull<<31:8ull<<60)|root;
        int n=rv32?10:9, s=rv32?2:3;
        for (int i=rv32?1:2; ; --i) {
            u64 addr=root*4096+(((va>>(12+i*n))&mask(n))<<s);
            if (i==leaf) {
                put(addr,s,(pa>>2)|flags);
                return addr;
            }
            ++root;
            put(addr,s,(root<<10)|V);
        }
    }

    void translations(bool narrow) {
        reset(narrow);
        u64 va=narrow?0xf6567820ull:0xffffffd176567820ull;
        u64 pa=narrow?0x300012000ull:0xdabcde80012000ull;
        auto pte=map_page(va,pa,rwx);
        put(pa+0x820,3,0xdeadbeef12345678);
        CHECK(run({load,va}).walks==(narrow?2:3));
        CHECK(run({load,va}).tlb);
        CHECK(run({load,va}).cache);
        CHECK(!run({fetch,va}).cache);
        CHECK(run({fetch,va}).cache);
        run({probe,va});
        run({amo,va});
        run({load,va,2,0,0});
        run({load,va,2,0,3});
        deny=pa+0x820;
        CHECK(run({store,va}).result.access);
        deny=all;
        satp |= 1ull<<(narrow?22:44);
        CHECK(!run({load,va}).tlb);
        // A changed PTE remains invisible until sfence.
        put(pte,narrow?2:3,0);
        CHECK(drive({load,va}).tlb);
        run({sfence});
        CHECK(run({load,va}).result.page);
        deny=pte;
        CHECK(run({load,va}).result.access);
        deny=all;
        error=pte;
        CHECK(drive({load,va}).result.access);
        error=all;
        if (!narrow) {
            CHECK(run({load,1ull<<38}).reads==0);
            CHECK(run({load,1ull<<63}).reads==0);
        }
        for (int level=0;level<=(narrow?1:2);++level) {
            for (u64 f : {u64(rwx),u64(V|R|W|A),u64(V|R|W|D),u64(V|X|U|A),
                          u64(V|X|A),u64(V|W|A),u64(V|A),u64(V|D),u64(V|U),
                          u64(V|R|A|U),u64(V|X|R|A|32),u64(rwx)|(u64(1)<<62)}) {
                run({sfence});
                map_page(va,ram,f,level);
                for (unsigned op : {fetch,load,store,amo,probe})
                    for (unsigned mode : {0u,1u})
                        for (int m=0;m<4;++m)
                            run({op,va,2,0,mode,bool(m&1),bool(m&2)});
            }
            if (level) {
                run({sfence});
                map_page(va,ram+4096,rwx,level);
                CHECK(run({load,va}).result.page);
            }
        }
        // Supervisor software updates a cached PTE, including the high
        // half of a D-line in narrow mode. Walker must observe it.
        reset(narrow);
        pte=map_page(va,pa,0);
        run({store,pte,narrow?2u:3u,(pa>>2)|rwx,3});
        run({sfence});
        CHECK(run({load,va}).walks==(narrow?1:2));
        run({fence_i});
    }

    void random_walks(bool narrow) {
        for (int i=0; i<3000; ++i) {
            reset(narrow);
            int level=rng()%(narrow?2:3);
            unsigned size=rng()%(narrow?3:4);
            u64 va=rng() & mask(narrow?32:39) & ~mask(size);
            if (!narrow && (va>>38)) va|=~mask(39);
            u64 pa=rng() & mask(narrow?34:56) & ~mask(12+level*(narrow?10:9));
            u64 flags=(rng()%2) ? (rwx | (rng() & 0x330)) : (rng() & 0x3ff);
            map_page(va,pa,flags,level);
            u64 actual=pa | (va & mask(12+level*(narrow?10:9)));
            put(actual,size,rng());
            unsigned mode=(flags&U)?0:1;
            force_retries=1;
            auto o=run({unsigned(rng()%3),va,size,rng(),mode,bool(rng()%2)});
            bool continues=level && (flags&(V|R|W|X|U|A|D))==V;
            CHECK(o.walks==unsigned((narrow?2:3)-level+continues));
            CHECK(!force_retries);
            run({load,va,size,0,mode,true});
            run({fence_i});
        }
    }

    void caches() {
        reset();
        run({fetch,ram});
        run({store,ram,3,0xfedcba9876543210});
        CHECK(backing.read(ram,3)==0);
        CHECK(drive({fetch,ram}).result.value==0);
        force_retries=3;
        CHECK(run({fence_i}).wb==1);
        CHECK(!run({fetch,ram}).cache);
        run({store,ram+1,0,0x77});
        error=ram;
        CHECK(drive({load,ram+128}).result.access);
        CHECK(drive({fence_i}).result.access);
        CHECK(run({load,ram}).cache);
        error=all;
        CHECK(run({load,ram+128}).wb==1);
        error=ram;
        CHECK(drive({load,ram}).result.access);
        error=all;
        CHECK(!run({load,ram}).cache);
        force_retries=4;
        CHECK(run({store,io+5,0,0xfe}).writes==1);
        CHECK(run({load,io+5,0}).reads==1);
        CHECK(run({load,io+5,0}).reads==1);
        error=io;
        CHECK(drive({store,io,2,123}).result.access);
        CHECK(!backing.read(io,2));
        error=all;
        for (int i=0;i<12000;++i) {
            unsigned size=rng()%4;
            u64 addr=(rng()%11==0?io:ram)+((rng()%1024)&~mask(size));
            run({rng()%2?load:store,addr,size,rng()});
            if (i%251==0) run({fence_i});
        }
        run({fence_i});
    }
};

int main() {
    System sys;
    sys.translations(true);
    sys.translations(false);
    sys.random_walks(true);
    sys.random_walks(false);
    sys.caches();
    std::cout << "PASS seed=0x5a320039 transactions=" << transactions << " cycles=" << cycles
              << " wait=" << waits << " retry=" << retries << " page_fault=" << faults
              << " access_fault=" << errors << " writeback=" << evictions << "\n";
}

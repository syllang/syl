#include "VCoherentPair.h"
#include <array>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <map>
#include <random>
#include <tuple>
#include <vector>

using U = uint64_t;
constexpr int load = -1, store = -2, flush = -3;
struct Op {
    int f;
    U addr = 0, val = 0;
    int size = 3;
    bool fault = false;
    unsigned delay = 0;
};
using Queue = std::deque<Op>;
using Results = std::array<std::vector<U>,2>;
using Cmd = std::tuple<U,U,bool,int>;

static U cycle;
#define CHECK(x) do { if (!(x)) { fprintf(stderr,"cycle %lu line %d %s\n",cycle,__LINE__,#x); abort(); } } while(0)

// The reference has no cache, arbitration or bus state. Apply operations
// directly to a byte map, in observed completion order.
struct Reference {
    std::map<U,uint8_t> bytes;
    U reservation[2];
    int sizes[2] = {-1,-1};
    U read(U addr, int n) {
        U ret = 0;
        for(int i=0;i<n;++i) ret |= U(bytes[addr+i]) << (8*i);
        return ret;
    }
    void complete(int h, const Op &op, U result, bool error) {
        const auto [f,a,v,s,bad,delay] = op;
        CHECK(error == bad);
        bool sc = f == 3;
        bool pass = sizes[h] == s && reservation[h] == a;
        if (sc || f == 2 || f == flush) sizes[h] = -1;
        if (error || f == flush) return;
        int n = 1 << s;
        U old = read(a,n), val = v;
        if (s == 2) val = uint32_t(v);
        if (sc) {
            CHECK(result == !pass);
            if (!pass) return;
        } else if (f != store) CHECK(old == result);
        if (f == 2) { reservation[h] = a; sizes[h] = s; return; }
        if (f == load) return;
        int64_t left = s == 2 ? int32_t(old) : int64_t(old);
        int64_t right = s == 2 ? int32_t(val) : int64_t(val);
        switch (f) {
            case 0: val += old; break;
            case 4: val ^= old; break;
            case 8: val |= old; break;
            case 12: val &= old; break;
            case 16: val = std::min(left,right); break;
            case 20: val = std::max(left,right); break;
            case 24: val = std::min(old,val); break;
            case 28: val = std::max(old,val); break;
            case 1: case 3: case store: break;
            default: CHECK(false);
        }
        for (int i=0;i<n;++i) bytes[a+i] = val >> (i*8);
        for (int i=0;i<2;++i)
            if (sizes[i]>=0 && (reservation[i]>>3)==(a>>3)) sizes[i]=-1;
    }
};

struct Bench {
    VCoherentPair d;
    Reference ref;
    std::map<U,U> ram;
    std::mt19937_64 rand;
    int wait=0, inject=0, clear=-1, stall=0, clear_at_stall=0;
    Cmd tx{}, held{};
    bool blocked=false;
    unsigned long count[2]{}, invalid=0,lost=0,wb=0,both=0,overtake=0,maxwait=0,failed=0,passed=0;
    explicit Bench(U seed):rand(seed) { reset(); }
    void edge() { d.clk=1; d.eval(); d.clk=0; cycle++; }
    void reset() {
        CHECK(!wait && !blocked);
        ram.clear();
        ref = Reference{};
        d.rst=1; d.v0=0; d.v1=0; d.clk=0; d.eval(); edge(); d.rst=0;
    }
    void drive(int h, Op op, bool valid) {
#define PIN(k,v) do { if (h) d.k##1=v; else d.k##0=v; } while(0)
        PIN(v,valid); PIN(addr,op.addr); PIN(size,op.size); PIN(data,op.val);
        PIN(atomic,op.f>=0); PIN(amo,op.f&31); PIN(flush,op.f==flush);
        PIN(wr,op.f!=load && op.f!=2);
        PIN(clear,clear==h);
#undef PIN
    }
    Results run(Queue a,Queue b) {
        Queue *q[2]={&a,&b};
        Results res;
        U ages[2]{};
        while (!a.empty() || !b.empty()) {
            if (stall && stall==clear_at_stall) clear=0;
            for(int h:{0,1}) {
                bool send = !q[h]->empty() && !q[h]->front().delay;
                drive(h,send?q[h]->front():Op{load},send);
                if (!send && !q[h]->empty()) --q[h]->front().delay;
                if (send) maxwait=std::max(maxwait,++ages[h]);
                CHECK(ages[h]<128);
            }
            if (clear>=0) ref.sizes[clear]=-1;
            clear=-1;
            auto [addr,data,wr,id]=tx;
            d.cmd_ready=(rand()%4)!=0;
            if (stall) { d.cmd_ready=0; --stall; }
            d.rsp_valid=wait==1;
            d.rsp_err=inject==1;
            d.rsp_id=id^(inject==2);
            d.rsp_data=ram[addr];
            d.eval();
            Cmd now{d.cmd_addr,d.cmd_data,d.cmd_write,d.cmd_id};
            if (blocked) CHECK(d.cmd_valid && held==now);
            blocked=d.cmd_valid && !d.cmd_ready;
            held=now;
            if (wait) {
                CHECK(d.rsp_ready && !d.cmd_valid);
                if (!--wait) {
                    if (wr && !inject) ram[addr]=data;
                    inject=0;
                }
            } else if (d.cmd_valid && d.cmd_ready) {
                CHECK(!(d.cmd_addr & 7) && d.cmd_mask==255);
                if (d.cmd_write) CHECK(ref.read(d.cmd_addr,8)==d.cmd_data);
                tx=now;
                wait=1+rand()%8;
            }
            invalid+=d.invalidated; lost+=d.lost; wb+=d.writeback; both+=d.contention;
            for(int h:{0,1}) if (h?d.ready1:d.ready0) {
                CHECK(h?d.v1:d.v0);
                U out=h?d.out1:d.out0;
                auto op=q[h]->front();
                ref.complete(h,op,out,h?d.fault1:d.fault0);
                if (op.f==3 && !op.fault) (out?failed:passed)++;
                if (d.rsp_ready && op.f==load && !op.fault) ++overtake;
                res[h].push_back(out);
                ages[h]=0; count[h]++; q[h]->pop_front();
            }
            edge();
        }
        CHECK(!wait && !blocked && !inject);
        return res;
    }
    void drain() {
        run({{flush}},{{flush}});
        for(auto [a,data]:ram) CHECK(ref.read(a,8)==data);
        for(auto [a,data]:ref.bytes) CHECK(uint8_t(ram[a&~U(7)]>>((a&7)*8))==data);
    }
};

int main(int argc,char **argv) {
    U seed=argc==2?strtoull(argv[1],nullptr,0):0x5c0de;
    Bench t(seed);
    // Atomic reservation survives local eviction, but overlapping peer
    // stores kill it, and a second SC cannot reuse even a failed attempt.
    t.run({{2},{load,8},{3,0,100},{3,0,101},{2}},{});
    t.run({},{{store,7,3,0}});
    t.run({{3,0,5},{2},{3,4,6,2},{3,0,7},{2}},{});
    t.clear=0;
    t.run({{3,0,8}},{});
    t.run({{load,1,0,2,true},{3,0,0,1,true},{7,0,0,3,true}},{});
    // Retain dirty data after a writeback error. Discard a mismatched refill.
    t.run({{store,0,123}},{});
    t.inject=1;
    t.run({},{{load,0,0,3,true}});
    t.run({},{{load}});
    t.inject=2;
    t.run({{load,16,0,3,true}},{});
    t.run({{load,16}},{{load}});
    t.run({{load,24}},{});
    auto bypass=t.overtake;
    t.run({{load,24,0,3,false,1}},{{load,32}});
    CHECK(t.overtake>bypass);
    t.run({{2,0},{load,8}},{});
    t.stall=4; t.clear_at_stall=3;
    t.run({{3,0,22}},{});
    t.drain();

    // Explore delay schedules with independent forbidden-outcome checks.
    for(unsigned i=0;i<512;++i) {
        unsigned x=i%8,y=(i/8)%8,z=(i/64)%8;
        t.reset();
        auto mp=t.run({{store,0,1},{store,8,1,3,false,x}},
                      {{load,8,0,3,false,y},{load,0,0,3,false,z}});
        CHECK(!mp[1][0] || mp[1][1]);
        t.reset();
        auto sb=t.run({{store,0,1},{load,8,0,3,false,x}},
                      {{store,8,1,3,false,y},{load,0,0,3,false,z}});
        CHECK(sb[0][1] || sb[1][1]);
        t.reset();
        auto lb=t.run({{load,0},{store,8,1,3,false,x}},
                      {{load,8,0,3,false,y},{store,0,1,3,false,z}});
        CHECK(!lb[0][0] || !lb[1][0]);
        t.reset();
        auto lr=t.run({{2},{3,0,1,3,false,x}},
                      {{2,0,0,3,false,y},{3,0,2,3,false,z}});
        CHECK(!lr[0][1] || !lr[1][1]);
        if (!lr[0][0] && !lr[1][0]) CHECK(lr[0][1]+lr[1][1]==1);
    }
    t.reset();
    // Continuous contention. Every increment must return a unique ticket.
    Queue adds(10000,Op{0,0,1});
    auto tickets=t.run(adds,adds);
    std::vector<bool> seen(20000,false);
    for (auto &stream:tickets) for (auto k:stream) {
        CHECK(k<seen.size() && !seen[k]); seen[k]=true;
    }
    t.drain();
    CHECK(t.ram[0]==20000);

    Queue a,b;
    int ops[]={load,load,load,store,store,0,1,2,3,4,8,12,16,20,24,28,flush};
    for (Queue *q:{&a,&b}) for (unsigned i=0;i<60000;++i) {
        int f=ops[t.rand()%std::size(ops)];
        int size=f>=0 ? 2+t.rand()%2 : t.rand()%4;
        U addr=(t.rand()%32 >> size)<<size;
        if (t.rand()%4==0) addr|=U(1)<<63;
        q->push_back({f,addr,t.rand(),size,false,unsigned(t.rand()%3)});
    }
    t.run(a,b);
    t.drain();
    CHECK(t.invalid && t.lost && t.wb && t.both && t.overtake && t.passed && t.failed);
    printf("PASS seed=%lu cycles=%lu completions=%lu/%lu maxwait=%lu invalidations=%lu "
           "lost=%lu writebacks=%lu contention=%lu bypass=%lu sc_pass=%lu sc_fail=%lu "
           "litmus=4x512 tickets=20000\n",seed,cycle,t.count[0],t.count[1],t.maxwait,
           t.invalid,t.lost,t.wb,t.both,t.overtake,t.passed,t.failed);
}

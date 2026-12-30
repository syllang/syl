module cluster_test;
    localparam X = `XLEN;
    bit clk=0,rst=1;
    integer ticks=0;
    always #5 clk = !clk;
    wire [X-1:0] boot0='hff8,boot1='hff8;
    localparam FP=`FP;
    localparam DP=(FP==2);
    localparam N=(FP==0 ? 64 : 4);
    localparam NT=N*4;
    wire iv0,iv1,retire0,retire1,exception0,exception1;
    wire [5:0] cause0,cause1;
    wire [X-1:0] ia0,ia1,pc0,pc1,data0,data1;
    wire [4:0] rd0,rd1;
    wire [31:0] insn0,insn1;
    wire ir0=ticks%5!=2,ir1=ticks%7!=4;
    wire cmd_valid,cmd_ready,cmd_write,rsp_valid,rsp_ready,rsp_err;
    wire [7:0] cmd_id,cmd_mask,rsp_id;
    wire [63:0] cmd_addr,cmd_data,rsp_data;
    wire invalidated,lost,writeback,contention;

    bit denied,wide,litmus,pmp_block,high;
    wire illegal=(X==32) && wide;
    function automatic [31:0] branch(input integer regno,input integer off);
        branch={off[12],off[10:5],5'd0,regno[4:0],3'd1,off[4:1],off[11],7'h63};
    endfunction
    function automatic [31:0] atom(input [4:0] op,input [4:0] rs,input [4:0] rd);
        atom={op,2'b11,rs,5'd1,2'b01,wide,rd,7'h2f};
    endfunction
    // Both harts increment the same translated counter twice per iteration,
    // alternating AMOADD.aqrl and retrying LR/SC.aqrl sequences.
    function automatic [31:0] rom(input [X-1:0] a);
        case(a)
            // Park a faulting hart at 0x200 while waiting for its peer.
            'hff8: rom='h20000513;
            'hffc: rom='h30551073;
            // Configure PMP NAPOT for memory, satp root PPN 1 and
            // MPRV with supervisor access. Distinct virtual aliases.
            'h1000: rom=high ? 'hff800093 : 'hfff00513; // li x10,-1
            'h1004: rom=high ? atom(2,0,5) : 'h3b051073; // csrw pmpaddr0,x10
            'h1008: rom=pmp_block ? 'h01900513 : 'h01f00513;
            'h100c: rom='h3a051073; // csrw pmpcfg0,x10
            'h1010: rom='h00100513;
            'h1014: rom=X==64 ? 'h03f51513 : 'h01f51513;
            'h1018: rom='h00150513;
            'h101c: rom='h18051073; // csrw satp,x10
            'h1020: rom='h12000073; // sfence.vma
            'h1024: rom='h00023537;
            'h1028: rom='h80050513;
            'h102c: rom='h30051073; // mstatus = MPRV | MPP.S | FS.Initial
            'h1030: rom='hf14020f3; // csrr x1,mhartid
            'h1034: rom='h00c09093;
            'h1038: rom='h00000067;
             0: rom='h10008093; // x1 = hart_id * 4096 + 256
             4: rom='h00100113; // x2 = 1
             8: rom=(N<<20) | 'h193; // x3 = N
            12: rom=atom(0,2,4);
            16: rom=atom(2,0,5);
            20: rom='h00128313; // x6 = x5 + 1
            24: rom=atom(3,6,7);
            28: rom=branch(7,-12);
            32: rom='hfff18193;
            36: rom=branch(3,-24);
            40: rom='h0080a403; // lw x8,8(x1) forces eviction
            44: rom=FP==0 ? 'h0000006f : DP ? 'h0100b087 : 'h0100a087; // f1=1.5
            48: rom=DP ? 'h02108153 : 'h00108153; // f2=f1+f1
            52: rom=DP ? 'h0020bc27 : 'h0020ac27; // store f2
            56: rom=DP ? 'h0180b483 : 'h0180a483; // x9 = bits of 3.0
            60: rom='h0080a403;
            default: rom='h0000006f;
        endcase
    endfunction
    // Message passing with explicit fences on both harts. Use separate
    // lines to require payload writeback before the flag is published.
    function automatic [31:0] mp(input [X-1:0] a, input bit h);
        if(a<8 || a>='hff8) mp=rom(a);
        else if(h) case(a)
             8: mp='h0080a503; // lw x10,8(x1)
            12: mp='hfe050ee3; // beq x10,x0,-4
            16: mp='h0ff0000f;
            20: mp='h0000a583; // lw x11,0(x1)
            default: mp='h0000006f;
        endcase
        else case(a)
             8: mp='h0020a023; // sw x2,0(x1)
            12: mp='h0ff0000f;
            16: mp='h0020a423; // sw x2,8(x1)
            default: mp='h0000006f;
        endcase
    endfunction
    wire [31:0] idata0=litmus ? mp(ia0,0) : rom(ia0);
    wire [31:0] idata1=litmus ? mp(ia1,1) : rom(ia1);
    CoherentCluster dut(.*);

    reg [63:0] mem[0:4095];
    localparam CELL=16'h4100/8;
    localparam HEAD=64'hffffffffffffff80;
    initial begin
        litmus=$test$plusargs("litmus");
        high=$test$plusargs("high");
        pmp_block=$test$plusargs("pmp");
        denied=$test$plusargs("denied");
        wide=$test$plusargs("wide");
        mem['h1000/8]='h801;
        mem['h2000/8]='hc01;
        mem[(X==64 ? 'h3000 : 'h2000)/8]=denied ? 'h1043 : 'h10c7;
        if(X==32) mem['h2000/8][63:32]=mem['h2000/8][31:0];
        else mem['h3000/8+1]=mem['h3000/8];
        mem[CELL+2]=DP ? 64'h3ff8000000000000 : 64'h3fc00000;
        mem[CELL+3]=0;
        mem[CELL]=wide ? HEAD : 64'hcafebabeffffff80;
        mem[CELL+1]=42;
        if(litmus) begin mem[CELL]=0; mem[CELL+1]=0; end
        repeat(3) @(negedge clk);
        rst=0;
    end

`ifdef AXI
    wire [63:0] axi_awaddr,axi_araddr,axi_wdata;
    wire [7:0] axi_awid,axi_arid,axi_awlen,axi_arlen,axi_wstrb;
    wire [2:0] axi_awsize,axi_arsize;
    wire [1:0] axi_awburst,axi_arburst;
    wire axi_awvalid,axi_arvalid,axi_wvalid,axi_wlast,axi_bready,axi_rready;
    wire axi_awready=ticks%3==1, axi_wready=ticks%4==2, axi_arready=ticks%3==0;
    wire [1:0] axi_bresp=0,axi_rresp=0;
    wire axi_rlast=1;
    bit axi_rvalid,aw,w;
    reg [7:0] axi_rid,axi_bid;
    reg [63:0] axi_rdata,wa,wd;
    wire axi_bvalid=aw&&w;
    BusClient client(.*);
    always @(posedge clk) begin
        if(axi_arready&&axi_arvalid) begin
            axi_rvalid<=1;
            axi_rid<=axi_arid;
            axi_rdata<=mem[axi_araddr>>3];
            if(axi_arsize!=3 || axi_arlen) $fatal(1,"AXI read");
        end else if(axi_rready) axi_rvalid<=0;
        if(axi_awready&&axi_awvalid) begin
            aw<=1; wa<=axi_awaddr; axi_bid<=axi_awid;
            if(axi_awsize!=3 || axi_awlen) $fatal(1,"AXI write");
        end
        if(axi_wready&&axi_wvalid) begin
            w<=1; wd<=axi_wdata;
            if(!axi_wlast || axi_wstrb!=255) $fatal(1,"AXI data");
        end
        if(axi_bvalid&&axi_bready) begin
            mem[wa>>3]<=wd; aw<=0; w<=0;
        end
    end
`elsif WB
    wire cyc,stb,we;
    wire [63:0] adr,dat_w;
    wire [7:0] sel;
    wire [63:0] dat_r=mem[adr];
    wire ack=cyc&&stb&&ticks%4==2,err=0;
    WishboneClient client(.*);
    always @(posedge clk) if(ack && we) begin
        if(sel!=255) $fatal(1,"Wishbone mask");
        mem[adr]<=dat_w;
    end
`else
    wire a_valid,a_corrupt,d_ready;
    wire [2:0] a_opcode,a_size,a_param;
    wire [7:0] a_source,a_mask;
    wire [63:0] a_data,a_address;
    wire a_ready=ticks%3==1;
    wire d_denied=0,d_corrupt=0;
    wire [1:0] d_param=0;
    wire [2:0] d_size=3;
    bit d_valid;
    reg [2:0] d_opcode;
    reg [7:0] d_source;
    reg [63:0] d_data;
    TileLinkClient client(.*);
    always @(posedge clk)
        if(a_ready && a_valid) begin
            if(a_mask!=255 || a_size!=3 || a_corrupt || (a_opcode!=4 && a_opcode!=0))
                $fatal(1,"TL command");
            d_valid<=1; d_source<=a_source;
            d_data<=mem[a_address>>3];
            d_opcode<=a_opcode==4 ? 1 : 0;
            if(!a_opcode) mem[a_address>>3]<=a_data;
        end else if(d_ready) d_valid<=0;
`endif

    bit [NT-1:0] seen;
    bit [1:0] finished;
    integer sc_ok[0:1],amo_ok[0:1];
    reg [X-1:0] saved[0:1];
    integer kills=0,retries=0,invalidations=0,backs=0;
    initial begin sc_ok[0]=0; sc_ok[1]=0; amo_ok[0]=0; amo_ok[1]=0; end
    task automatic ticket(input [X-1:0] value);
        integer k;
        begin
            k=value[7:0]^128;
            if(k>=NT || value !== X'(HEAD+k) || seen[k]) $fatal(1,"invalid ticket %h",value);
            seen[k]=1;
        end
    endtask
    task automatic commit(input integer h,input [X-1:0] pc,input [4:0] rd,input [X-1:0] data);
        case(pc)
            12: begin
                if(rd!==4 || denied) $fatal(1,"amo rd");
                ticket(data);
                amo_ok[h]++;
            end
            16: begin
                if(rd!==5) $fatal(1,"lr rd");
                saved[h]=data;
            end
            24: begin
                if(rd!==7 || (data!==0 && data!==1)) $fatal(1,"sc rd");
                if(data==0) begin ticket(saved[h]); sc_ok[h]++; end
                else retries++;
            end
            56: if(rd!==9 || data!==(DP ? 64'h4008000000000000 : 64'h40400000))
                $fatal(1,"FP result %h",data);
            40,60: begin
                if(data!==42 || rd!==8) $fatal(1,"eviction read");
                if(pc==60 || FP==0) finished[h]=1;
            end
        endcase
    endtask
    wire [5:0] expected=high ? 5 : illegal ? 2 : pmp_block ? 7 : 15;
    bit saw_flag;
    always @(posedge clk) if(!rst) begin
        ticks<=ticks+1;
        if(ticks>30000) $fatal(1,"timeout %h %h",pc0,pc1);
        if(high && cmd_valid) $fatal(1,"oversized physical address escaped to memory");
        if(cmd_valid && cmd_ready && cmd_write && (denied || pmp_block || (cmd_addr!=='h4100 && cmd_addr!=='h4118 && !(litmus && cmd_addr=='h4108))))
            $fatal(1,"unexpected writeback %h",cmd_addr);
        if(lost) kills++;
        if(invalidated) invalidations++;
        if(writeback) backs++;
        if(exception0 || exception1) begin
            if(!(denied||illegal||pmp_block||high) || (exception0 && cause0!==expected) ||
               (exception1 && cause1!==expected))
                $fatal(1,"exception %h/%h %h/%h",pc0,cause0,pc1,cause1);
            if(exception0) finished[0]=1;
            if(exception1) finished[1]=1;
            if(&finished) begin
                if(high) $display("PASS RV64 out-of-range LR access faults both harts");
                else if(illegal) $display("PASS RV32 illegal AMO.D both harts");
                else if(pmp_block) $display("PASS RV%0d PMP AMO access faults both harts",X);
                else $display("PASS RV%0d read-only AMO page faults both harts",X);
                $finish;
            end
        end
        if(litmus && retire1 && pc1==8 && data1===1 && rd1===10) saw_flag=1;
        if(litmus && retire1 && pc1==20) begin
            if(!saw_flag || rd1!==11 || data1!==1) $fatal(1,"MP stale payload");
            $display("PASS RV%0d fenced message passing across virtual aliases",X);
            $finish;
        end
        if(!litmus && retire0) commit(0,pc0,rd0,data0);
        if(!litmus && retire1) commit(1,pc1,rd1,data1);
        if(&finished && !denied && !illegal && !pmp_block && !high) begin
            if(FP!=0 && mem[CELL+3]!==(DP ? 64'h4008000000000000 : 64'h40400000))
                $fatal(1,"FP writeback");
            if(!kills || !retries || !(&seen) || amo_ok[0]!=N || amo_ok[1]!=N || sc_ok[0]!=N || sc_ok[1]!=N ||
               !invalidations || !backs || mem[CELL] !== (wide ? HEAD+NT : 64'hcafebabeffffff80+NT-(NT==256 ? 64'h100000000 : 0)))
                $fatal(1,"incorrect counter %h",mem[CELL]);
            $display("PASS RV%0d fp=%0d wide=%b cycles=%0d tickets=%0d lost=%0d retries=%0d invalidations=%0d writebacks=%0d",
                X,FP,wide,ticks,NT,kills,retries,invalidations,backs);
            $finish;
        end
    end
endmodule

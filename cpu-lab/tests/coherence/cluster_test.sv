module cluster_test;
    localparam X = `XLEN;
    bit clk=0,rst=1;
    integer ticks=0;
    always #5 clk = !clk;
    wire [X-1:0] boot0=0,boot1=0;
    wire [63:0] satp0=X==64 ? 64'h8000000000000001 : 64'h80000001;
    wire [63:0] satp1=satp0;
    wire [1:0] priv0=1,priv1=1;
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

    bit denied,wide;
    wire illegal=(X==32) && wide;
    function automatic [31:0] branch(input integer regno,input integer off);
        branch={off[12],off[10:5],5'd0,regno[4:0],3'd1,off[4:1],off[11],7'h63};
    endfunction
    function automatic [31:0] atom(input [4:0] op,input [4:0] rs,input [4:0] rd);
        atom={op,2'b11,rs,5'd1,2'b01,wide,rd,7'h2f};
    endfunction
    // Both harts increment the same translated counter 128 times,
    // alternating AMOADD.aqrl and retrying LR/SC.aqrl sequences.
    function automatic [31:0] rom(input [X-1:0] a);
        case(a)
             0: rom='h10000093; // x1 = 256
             4: rom='h00100113; // x2 = 1
             8: rom='h04000193; // x3 = 64
            12: rom=atom(0,2,4);
            16: rom=atom(2,0,5);
            20: rom='h00128313; // x6 = x5 + 1
            24: rom=atom(3,6,7);
            28: rom=branch(7,-12);
            32: rom='hfff18193;
            36: rom=branch(3,-24);
            40: rom='h0080a403; // lw x8,8(x1) forces eviction
            default: rom='h0000006f;
        endcase
    endfunction
    wire [31:0] idata0=rom(ia0),idata1=rom(ia1);
    CoherentCluster dut(.*);

    reg [63:0] mem[0:4095];
    localparam CELL=16'h4100/8;
    localparam HEAD=64'hffffffffffffff80;
    initial begin
        denied=$test$plusargs("denied");
        wide=$test$plusargs("wide");
        mem['h1000/8]='h801;
        mem['h2000/8]='hc01;
        mem[(X==64 ? 'h3000 : 'h2000)/8]=denied ? 'h1043 : 'h10c7;
        mem[CELL]=wide ? HEAD : 64'hcafebabeffffff80;
        mem[CELL+1]=42;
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

    bit [255:0] seen;
    bit [1:0] finished;
    integer sc_ok[0:1],amo_ok[0:1];
    reg [X-1:0] saved[0:1];
    integer kills=0,retries=0,invalidations=0,backs=0;
    initial begin sc_ok[0]=0; sc_ok[1]=0; amo_ok[0]=0; amo_ok[1]=0; end
    task automatic ticket(input [X-1:0] value);
        integer k;
        begin
            k=value[7:0]^128;
            if(value !== X'(HEAD+k) || seen[k]) $fatal(1,"invalid ticket %h",value);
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
            40: begin
                if(data!==42 || rd!==8) $fatal(1,"eviction read");
                finished[h]=1;
            end
        endcase
    endtask
    always @(posedge clk) if(!rst) begin
        ticks<=ticks+1;
        if(ticks>30000) $fatal(1,"timeout %h %h",pc0,pc1);
        if(cmd_valid && cmd_ready && cmd_write && (denied || cmd_addr!=='h4100))
            $fatal(1,"unexpected writeback %h",cmd_addr);
        if(lost) kills++;
        if(invalidated) invalidations++;
        if(writeback) backs++;
        if(exception0 || exception1) begin
            if(!(denied||illegal) || (exception0 && cause0!==(illegal?2:15)) ||
               (exception1 && cause1!==(illegal?2:15)))
                $fatal(1,"exception %h/%h %h/%h",pc0,cause0,pc1,cause1);
            if(exception0) finished[0]=1;
            if(exception1) finished[1]=1;
            if(&finished) begin
                if(illegal) $display("PASS RV32 illegal AMO.D both harts");
                else
                $display("PASS RV%0d read-only AMO page faults both harts",X);
                $finish;
            end
        end
        if(retire0) commit(0,pc0,rd0,data0);
        if(retire1) commit(1,pc1,rd1,data1);
        if(&finished && !denied && !illegal) begin
            if(!kills || !retries || !(&seen) || amo_ok[0]!=64 || amo_ok[1]!=64 || sc_ok[0]!=64 || sc_ok[1]!=64 ||
               !invalidations || !backs || mem[CELL] !== (wide ? 64'h80 : 64'hcafebabe00000080))
                $fatal(1,"incorrect counter %h",mem[CELL]);
            $display("PASS RV%0d wide=%b cycles=%0d tickets=256 lost=%0d retries=%0d invalidations=%0d writebacks=%0d",
                X,wide,ticks,kills,retries,invalidations,backs);
            $finish;
        end
    end
endmodule

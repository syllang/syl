`timescale 1ns/1ps
// Two independent asynchronous 1M x 32 SRAMs. Sample every low WE at
// mid-cycle, including adjacent writes by the reference controller.
module sram_test(
    input clk, ce_n, oe_n, we_n, input [3:0] be_n, input [19:0] addr,
    inout wire [31:0] data
);
    reg [31:0] words[0:1048575];
    integer i;
    assign data = (!ce_n && !oe_n && we_n) ? words[addr] : 32'bz;
    always @(negedge clk) if (!ce_n && !we_n) begin
        if (!oe_n || ^data === 1'bx || ^addr === 1'bx) $fatal(1,"bad SRAM bus");
        for(i=0;i<4;i=i+1)
            if(!be_n[i]) words[addr][8*i+:8] <= data[8*i+:8];
    end
endmodule

module system_test;
    reg clk_50M=0, reset_btn=1, rxd=1;
    always #10 clk_50M = ~clk_50M;
    wire txd, uart_rdn, uart_wrn;
    wire [31:0] base_ram_data, ext_ram_data;
    wire [19:0] base_ram_addr, ext_ram_addr;
    wire [3:0] base_ram_be_n, ext_ram_be_n;
    wire base_ram_ce_n, base_ram_we_n, base_ram_oe_n;
    wire ext_ram_ce_n, ext_ram_we_n, ext_ram_oe_n;
    thinpad_top dut(
`ifdef REFERENCE
        .touch_btn(4'b0),
`endif
        .clk_50M(clk_50M), .reset_btn(reset_btn), .rxd(rxd), .txd(txd),
        .uart_rdn(uart_rdn), .uart_wrn(uart_wrn),
        .base_ram_data(base_ram_data), .base_ram_addr(base_ram_addr),
        .base_ram_be_n(base_ram_be_n), .base_ram_ce_n(base_ram_ce_n),
        .base_ram_oe_n(base_ram_oe_n), .base_ram_we_n(base_ram_we_n),
        .ext_ram_data(ext_ram_data), .ext_ram_addr(ext_ram_addr),
        .ext_ram_be_n(ext_ram_be_n), .ext_ram_ce_n(ext_ram_ce_n),
        .ext_ram_oe_n(ext_ram_oe_n), .ext_ram_we_n(ext_ram_we_n)
    );
    wire clk = dut.clk_cpu;
    sram_test base(clk, base_ram_ce_n, base_ram_oe_n, base_ram_we_n,
                  base_ram_be_n, base_ram_addr, base_ram_data);
    sram_test ext(clk, ext_ram_ce_n, ext_ram_oe_n, ext_ram_we_n,
                 ext_ram_be_n, ext_ram_addr, ext_ram_data);
    integer cycle=0;
    reg [31:0] last_pc=0;
`ifdef REFERENCE
    // The checked-in RTL does not reset the tag array. Match the two-state
    // start used by Verilator in the four-state reference diagnostic.
    integer idx, last_commit=0;
    initial for(idx=0;idx<64;idx=idx+1)
        dut.core.ICachePlugin_logic_storage_tagLruRam[idx]=0;
    always @(posedge clk) begin
        if (dut.core.CommitPlugin_commitSlotLogs_0_doCommit) last_commit <= cycle;
        if (cycle-last_commit > 8192) begin
            $display("ROB pc=%h valid=%b can_commit=%b",
                dut.core.CommitPlugin_commitSlotLogs_0_pc,
                dut.core.CommitPlugin_commitSlotLogs_0_valid,
                dut.core.CommitPlugin_commitSlotLogs_0_canCommit);
            $display("SQ full=%b alloc=%d free=%d head pc=%h addr=%h valid=%b committed=%b",
                dut.core.StoreRingBufferPlugin_logic_storage_isFull,
                dut.core.StoreRingBufferPlugin_logic_storage_allocPtrReg,
                dut.core.StoreRingBufferPlugin_logic_storage_freePtrReg,
                dut.core.StoreRingBufferPlugin_logic_pop_write_logic_headSlot_pc,
                dut.core.StoreRingBufferPlugin_logic_pop_write_logic_headSlot_addr,
                dut.core.StoreRingBufferPlugin_logic_pop_write_logic_headSlot_valid,
                dut.core.StoreRingBufferPlugin_logic_pop_write_logic_headSlot_isCommitted);
            $fatal(1,"no retirement since cycle %d pc=%h",last_commit,last_pc);
        end
    end
`endif
    always @(posedge clk) begin
        cycle <= cycle + 1;
`ifdef REFERENCE
        if (dut.core.CommitPlugin_commitSlotLogs_0_doCommit)
            last_pc <= dut.core.CommitPlugin_commitSlotLogs_0_pc;
`else
        if (!dut.rst) begin
            if (dut.retire_valid) begin
                last_pc <= dut.retire_pc;
                if (dut.retire_fault != 0) $fatal(1,"fault %d at %h",dut.retire_fault,dut.retire_pc);
            end
            if (dut.serial_error || dut.halted) $fatal(1,"stopped at %h",last_pc);
        end
`endif
    end

    reg [31:0] host[0:1023];
    reg [7:0] expected[0:1023];
    integer div, sent=0, received=0, nhost, ntx;
    integer bit_num, bit_pos, f, i;
    reg [7:0] ch;
    initial begin
        if (!$value$plusargs("div=%d",div) || !$value$plusargs("nhost=%d",nhost)
            || !$value$plusargs("ntx=%d",ntx)) $fatal(1,"missing transcript sizes");
        for(i=0;i<1048576;i=i+1) begin base.words[i]=0; ext.words[i]=0; end
        $readmemh("kernel.hex",base.words,0,3165);
        $readmemh("host.hex",host,0,nhost-1);
        $readmemh("expected.hex",expected,0,ntx-1);
        repeat(12) @(negedge clk_50M); reset_btn=0;
        repeat(500000 + (div*15+4096)*(nhost+ntx)) @(posedge clk);
        $fatal(1,"timeout TX=%d RX=%d pc=%h",received,sent,last_pc);
    end
    initial begin
        wait (!reset_btn);
        while (sent < nhost) begin
            wait (received >= host[sent][31:8]);
            repeat(32) @(negedge clk);
            $display("RX %0d %02x",cycle,host[sent][7:0]);
            rxd=0; repeat(div) @(negedge clk);
            for(bit_num=0;bit_num<8;bit_num=bit_num+1) begin
                rxd=host[sent][bit_num]; repeat(div) @(negedge clk);
            end
            rxd=1; repeat(div) @(negedge clk);
            sent=sent+1;
        end
    end
    initial begin
        wait (!reset_btn);
        forever begin
            @(negedge txd);
            repeat(div/2) @(posedge clk);
            if (txd !== 0) $fatal(1,"false start");
            for(bit_pos=0;bit_pos<8;bit_pos=bit_pos+1) begin
                repeat(div) @(posedge clk);
                ch[bit_pos]=txd;
            end
            repeat(div) @(posedge clk);
            if (txd !== 1) $fatal(1,"bad stop");
            $display("TX %0d %02x",cycle,ch);
            if(received>=ntx || ch !== expected[received])
                $fatal(1,"TX[%d] expected %h at pc=%h",received,expected[received],last_pc);
            received=received+1;
        end
    end
    initial begin
        wait(!reset_btn); wait(received==ntx);
        repeat(4096+div*12) @(posedge clk);
        if(sent != nhost || !uart_rdn || !uart_wrn || !txd) $fatal(1,"unfinished UART");
        f=$fopen("memory.hex","w");
        for(i=0;i<1048576;i=i+1) begin
            if (base.words[i] !== 0) $fdisplay(f,"%08x %08x",i*4,base.words[i]);
            if (ext.words[i] !== 0) $fdisplay(f,"%08x %08x",4194304+i*4,ext.words[i]);
        end
        $fclose(f);
        $display("PASS TX=%0d RX=%0d cycles=%0d pc=%h",received,sent,cycle,last_pc);
        $finish;
    end
endmodule

// All three modules below are emitted independently from Syl. Exercise
// held MMU requests with separately stalled downstream AXI channels.
module test_bus;
    bit clk=0, rst=1, valid, rv32, mxr, sum, deny, uncached, expand_read;
    bit [2:0] op;
    bit [63:0] va, wdata, satp;
    bit [1:0] size, priv;
    wire ready, page_fault, access_fault, ptw, tlb_hit, cache_hit, writeback;
    wire [63:0] rdata, check_pa;
    wire [1:0] check_size;
    wire mem_valid, mem_store, mem_ready, mem_error, mem_retry;
    wire [63:0] mem_addr, mem_wdata, mem_rdata;
    wire [1:0] mem_size;
    wire cmd_valid, cmd_ready, cmd_write, rsp_valid, rsp_ready, rsp_err;
    wire [7:0] cmd_id, cmd_mask, rsp_id;
    wire [63:0] cmd_addr, cmd_data, rsp_data;
    wire [63:0] axi_awaddr, axi_wdata, axi_araddr;
    wire [7:0] axi_awid, axi_arid, axi_awlen, axi_arlen, axi_wstrb;
    wire [2:0] axi_awsize, axi_arsize;
    wire [1:0] axi_awburst, axi_arburst;
    wire axi_awvalid, axi_wvalid, axi_wlast, axi_arvalid, axi_rready, axi_bready;
    bit axi_awready, axi_wready, axi_arready, axi_rvalid, axi_rlast, axi_bvalid;
    bit [7:0] axi_rid, axi_bid;
    bit [63:0] axi_rdata;
    bit [1:0] axi_rresp, axi_bresp;
    Mmu mmu(.*);
    MmuBus bridge(.*);
    BusClient client(.*);

    always #5 clk = !clk;
    int commands=0;
    always @(posedge clk)
        if (cmd_valid && cmd_ready) commands <= commands+1;
    initial #10000 $fatal(1, "timeout");

    task automatic begin_op(input bit [2:0] kind, input bit [63:0] addr, input bit [1:0] width);
        op=kind; va=addr; size=width; valid=1;
    endtask
    task automatic finish_op(input bit failed);
        do @(posedge clk); while (!ready);
        if (page_fault || access_fault!==failed) $fatal(1, "fault mismatch");
        @(negedge clk);
        valid=0;
    endtask
    task automatic respond_read(input bit [63:0] addr, data, input bit bad_id);
        while (!axi_arvalid) @(negedge clk);
        repeat (3) begin
            if (axi_araddr!==addr || axi_arsize!==3 || axi_arlen!==0 ||
                axi_arid!==commands[7:0]-8'd1) $fatal(1, "AR");
            @(negedge clk);
        end
        axi_rid=axi_arid+bad_id;
        axi_arready=1;
        @(negedge clk);
        axi_arready=0;
        repeat (2) @(negedge clk);
        axi_rvalid=1; axi_rlast=1; axi_rdata=data;
        if (!axi_rready) $fatal(1, "R");
        @(negedge clk);
        axi_rvalid=0;
    endtask
    task automatic respond_write(input bit [63:0] addr, data, input bit [7:0] strobe);
        while (!axi_wvalid) @(negedge clk);
        if (axi_wdata!==data || axi_wstrb!==strobe || !axi_wlast) $fatal(1, "W");
        axi_wready=1;
        @(negedge clk);
        axi_wready=0;
        repeat (4) begin
            if (!axi_awvalid || axi_awaddr!==addr || axi_awsize!==3 ||
                axi_awid!==commands[7:0]-8'd1 || axi_wvalid) $fatal(1, "AW");
            @(negedge clk);
        end
        axi_bid=axi_awid;
        axi_awready=1;
        @(negedge clk);
        axi_awready=0;
        repeat (4) @(negedge clk);
        axi_bvalid=1;
        if (!axi_bready) $fatal(1, "B");
        @(negedge clk);
        axi_bvalid=0;
    endtask

    initial begin
        repeat (3) @(negedge clk);
        rst=0;
        uncached=1;
        begin_op(1,64'h10000005,0);
        finish_op(1);
        if (commands!=0) $fatal(1, "expanded unsafe MMIO read");
        expand_read=1;
        begin_op(1,64'h10000005,0);
        fork
            respond_read(64'h10000000,64'h123456789abcdef0,0);
            begin
                do @(posedge clk); while (!ready);
                if (access_fault || rdata!==64'h56) $fatal(1, "read lane");
                @(negedge clk);
            end
        join
        begin_op(2,64'h10000006,1);
        wdata=64'hcafe;
        fork
            respond_write(64'h10000000,64'hcafe000000000000,8'hc0);
            finish_op(0);
        join
        begin_op(1,64'h10000000,3);
        fork
            respond_read(64'h10000000,0,1);
            finish_op(1);
        join
        uncached=0;
        begin_op(2,64'h80000002,1);
        fork
            respond_read(64'h80000000,64'h0123456789abcdef,0);
            finish_op(0);
        join
        begin_op(4,0,0);
        fork
            respond_write(64'h80000000,64'h01234567cafecdef,8'hff);
            finish_op(0);
        join
        if (commands!=5) $fatal(1, "duplicate/drop");
        $display("PASS AXI MMU commands=%0d", commands);
        $finish;
    end
endmodule

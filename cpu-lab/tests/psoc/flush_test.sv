`timescale 1ns/1ps
module flush_test;
    reg clk=0, rst=1;
    always #3.333 clk=!clk;
    integer cycle=0, i, count, limit;
    reg [31:0] base [0:1048575];
    reg [31:0] ext [0:1048575];
    wire [19:0] ia, da;
    wire [31:0] id, dd;
    wire ie, de, iw, dw;
    wire [3:0] im, dm;
    wire commit;
    wire [31:0] pc;
`ifdef REFERENCE
    CoreNSCSCC dut(.clk(clk), .reset(rst), .io_switch_btn(1'b0),
        .io_isram_dout(ie && iw ? 32'b0 : base[ia]), .io_isram_addr(ia),
        .io_isram_din(id), .io_isram_en(ie), .io_isram_we(iw), .io_isram_wmask(im),
        .io_dsram_dout(de && dw ? 32'b0 : ext[da]), .io_dsram_addr(da),
        .io_dsram_din(dd), .io_dsram_en(de), .io_dsram_we(dw), .io_dsram_wmask(dm),
        .io_uart_ar_ready(1'b0), .io_uart_r_bits_id(8'b0), .io_uart_r_bits_resp(2'b0),
        .io_uart_r_bits_data(32'b0), .io_uart_r_bits_last(1'b0), .io_uart_r_valid(1'b0),
        .io_uart_aw_ready(1'b0), .io_uart_w_ready(1'b0), .io_uart_b_bits_id(8'b0),
        .io_uart_b_bits_resp(2'b0), .io_uart_b_valid(1'b0));
    assign commit=dut.CommitPlugin_commitSlotLogs_0_doCommit;
    assign pc=dut.CommitPlugin_commitSlotLogs_0_pc;
    always @(posedge clk) if (!rst) begin
        if (dut.CommitPlugin_logic_scheduedFlush) $display("FLUSH %0d",cycle);
        $display("AGU %0d queued=%0d flush=%b drain=%b valid=%b pc=%h addr=%h nextWait3=%b",
            cycle,dut.LsuEU_LsuEuPlugin_hw_aguPort_output_fifo_io_occupancy,
            dut.ROBPlugin_aggregatedFlushSignal_valid,
            dut.ROBPlugin_aggregatedFlushSignal_valid_regNext,
            dut.StoreRingBufferPlugin_hw_pushPortInst_valid,
            dut.StoreRingBufferPlugin_hw_pushPortInst_payload_pc,
            dut.StoreRingBufferPlugin_hw_pushPortInst_payload_addr,
            dut.StoreRingBufferPlugin_logic_slotsNext_3_waitRsp);
        $display("SQ %0d alloc=%d free=%d full=%b head=%b committed=%b waitRsp=%b addr=%h push=%b pop=%b apply=%b",
            cycle,dut.StoreRingBufferPlugin_logic_storage_allocPtrReg,
            dut.StoreRingBufferPlugin_logic_storage_freePtrReg,
            dut.StoreRingBufferPlugin_logic_storage_isFull,
            dut.StoreRingBufferPlugin_logic_pop_write_logic_headSlot_valid,
            dut.StoreRingBufferPlugin_logic_pop_write_logic_headSlot_isCommitted,
            dut.StoreRingBufferPlugin_logic_pop_write_logic_headSlot_waitRsp,
            dut.StoreRingBufferPlugin_logic_pop_write_logic_headSlot_addr,
            dut.StoreRingBufferPlugin_logic_doPush,
            dut.StoreRingBufferPlugin_logic_doPop,
            dut.StoreRingBufferPlugin_logic_flush_pipeline_isApplying);
    end
`else
    wire i_valid,i_ready,i_rsp_valid,i_rsp_error,d_valid,d_ready,d_rsp_valid,d_rsp_error,d_write;
    wire [31:0] i_addr,i_rsp_data,d_addr,d_rsp_data,d_wdata;
    wire [3:0] d_mask;
    wire ram_we,ram_drive,tx,serial_error,halted;
    wire [3:0] retire_fault;
    wire [31:0] retire_insn,retire_data,retire_next;
    wire [4:0] retire_rd;
    Parallax dut(.retire_valid(commit), .retire_pc(pc), .*);
    Peripherals bus(.base_in(base[ia]), .ext_in(ext[da]), .rx(1'b1),
        .base_en(ie), .ext_en(de), .ram_addr(da), .ram_out(dd), .ram_mask(dm), .*);
    assign ia=da;
    assign iw=ram_we;
    assign dw=ram_we;
    always @(posedge clk) if (!rst && (halted || (commit && retire_fault!=0)))
        $fatal(1,"fault at %h",pc);
`endif
    initial begin
`ifdef REFERENCE
        for(i=0;i<64;i=i+1) dut.ICachePlugin_logic_storage_tagLruRam[i]=0;
`endif
        if (!$value$plusargs("words=%d",count) || !$value$plusargs("cycles=%d",limit))
            $fatal(1,"missing input");
        $readmemh("image.hex",base,0,count-1);
        for(i=0;i<64;i=i+1) ext['hfc000+i]='ha5a5a5a5;
        repeat(8) @(negedge clk); rst=0;
        repeat(limit) @(negedge clk);
        for(i=0;i<64;i=i+1) $display("FINAL %08x %08x",32'h807f0000+i*4,ext['hfc000+i]);
        $finish;
    end
    always @(posedge clk) if (!rst) begin
        if (commit) $display("COMMIT %0d %08x",cycle,pc);
        if (ie && iw) $fatal(1,"unexpected code store");
        if (de && dw) begin
            if (dm !== 15) $fatal(1,"bad st.w mask");
            ext[da] <= dd;
            $display("STORE %0d %08x %08x",cycle,32'h80400000+da*4,dd);
        end
        cycle <= cycle+1;
    end
endmodule

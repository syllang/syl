`timescale 1ns/1ps
module core_test;
    reg clk = 0, reset = 1;
    always #3.333 clk = !clk;
    integer cycles = 0;
    integer max_cycles, words, byte_idx;
    reg [31:0] base [0:1048575];
    reg [31:0] ext [0:1048575];
    wire [19:0] ia, da;
    wire [31:0] id, dd;
    wire ie, de, iw, dw;
    wire [3:0] im, dm;
    wire [31:0] prf [0:63];
    `include "prf.svh"
    CoreNSCSCC dut(
        .clk(clk), .reset(reset), .io_switch_btn(1'b0),
        .io_isram_dout(ie && iw ? 32'b0 : base[ia]), .io_isram_addr(ia),
        .io_isram_din(id), .io_isram_en(ie), .io_isram_we(iw), .io_isram_wmask(im),
        .io_dsram_dout(de && dw ? 32'b0 : ext[da]), .io_dsram_addr(da),
        .io_dsram_din(dd), .io_dsram_en(de), .io_dsram_we(dw), .io_dsram_wmask(dm),
        .io_uart_ar_ready(1'b0), .io_uart_r_bits_id(8'b0), .io_uart_r_bits_resp(2'b0),
        .io_uart_r_bits_data(32'b0), .io_uart_r_bits_last(1'b0), .io_uart_r_valid(1'b0),
        .io_uart_aw_ready(1'b0), .io_uart_w_ready(1'b0), .io_uart_b_bits_id(8'b0),
        .io_uart_b_bits_resp(2'b0), .io_uart_b_valid(1'b0)
    );
    initial begin
        if (!$test$plusargs("cold_x"))
            for (byte_idx = 0; byte_idx < 64; byte_idx = byte_idx + 1)
                dut.ICachePlugin_logic_storage_tagLruRam[byte_idx] = 0;
        if (!$value$plusargs("cycles=%d", max_cycles) || !$value$plusargs("words=%d", words))
            $fatal(1, "Missing run parameters");
        $readmemh("image.hex", base, 0, words-1);
        repeat (8) @(negedge clk);
        reset = 0;
        repeat (max_cycles) @(negedge clk);
        $finish;
    end
    wire [5:0] pd = dut.ROBPlugin_robComponent_io_commit_0_entry_payload_uop_rename_physDest_idx;
    wire [4:0] rd = dut.ROBPlugin_robComponent_io_commit_0_entry_payload_uop_decoded_archDest_idx;
    wire write_rd = dut.CommitPlugin_commitSlotLogs_0_allocatesPhysDest;
    wire [4:0] lq = dut.LoadRingBufferPlugin_logic_storage_allocPtrReg;
    wire [4:0] sq = dut.StoreRingBufferPlugin_logic_storage_allocPtrReg;
    reg [4:0] old_lq = 0, old_sq = 0;
    always @(posedge clk) if (!reset) begin
        if ($test$plusargs("queues") && (old_lq != lq || old_sq != sq))
            $display("QUEUE %0d %0d %0d", cycles, lq, sq);
        old_lq <= lq;
        old_sq <= sq;
        if (dut.io_uart_ar_valid || dut.io_uart_aw_valid || dut.io_uart_w_valid)
            $fatal(1, "UART access in SRAM-only program");
        if (ie && iw) $display("STORE %0d %08x %x %08x", cycles, {10'h200,ia,2'b00}, im, id);
        if (de && dw) $display("STORE %0d %08x %x %08x", cycles, 32'h80400000 | {10'd0,da,2'b00}, dm, dd);
        for (byte_idx = 0; byte_idx < 4; byte_idx = byte_idx + 1) begin
            if (ie && iw && im[byte_idx]) base[ia][8*byte_idx+:8] <= id[8*byte_idx+:8];
            if (de && dw && dm[byte_idx]) ext[da][8*byte_idx+:8] <= dd[8*byte_idx+:8];
        end
        if (dut.CommitPlugin_commitSlotLogs_0_doCommit)
            $display("COMMIT %0d %08x %0d %08x %0d %0d %0d", cycles,
                dut.CommitPlugin_commitSlotLogs_0_pc, write_rd ? rd : 0, write_rd ? prf[pd] : 0,
                dut.CommitPlugin_commitSlotLogs_0_robPtr, dut.CommitPlugin_logic_mispredictedBranchCanCommit,
                dut.ROBPlugin_robComponent_io_commit_0_entry_status_hasException);
        if (dut.CommitPlugin_logic_scheduedFlush)
            $display("FLUSH %0d %08x", cycles, dut.CommitPlugin_logic_hardRedirectTarget);
        if (`MUL_READ)
            $display("MUL %0d %08x %08x", cycles, dut.multiplierBlackbox_A, dut.multiplierBlackbox_B);
        if (`MUL_WRITE)
            $display("PRODUCT %0d %016x", cycles, dut.multiplierBlackbox_P);
        cycles <= cycles + 1;
    end
endmodule

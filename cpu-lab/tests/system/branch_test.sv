// Isolated instruction responder. The board has no SRAM at UART - 8.
// Neither host can encode a PC-relative branch from SRAM to this window.
module branch_test;
    localparam UART = 32'hbfd00000;
    reg clk = 0, rst = 1, response = 0;
    wire valid, fetch, take, retire, fault, halted, trap, write;
    wire [31:0] addr, pc, next_pc, insn;
    wire [7:0] id;
    wire [31:0] branch = $test$plusargs("la") ? 32'h50000800 : 32'h00000463;
    SystemHost dut(.clk(clk), .rst(rst), .boot_pc(UART-8), .stop_pc(32'b0),
        .cmd_ready(1'b1), .cmd_valid(valid), .cmd_addr(addr), .cmd_id(id), .cmd_write(write),
        .rsp_valid(response), .rsp_ready(take), .rsp_data(branch), .rsp_id(8'hff),
        .rsp_err(1'b0), .retire(retire), .pc(pc), .next_pc(next_pc), .insn(insn),
        .trap(trap), .fault(fault), .halted(halted), .fetch(fetch));
    integer cycle, commands = 0, retires = 0, retired_at = -1;
    initial begin
        for (cycle=0; cycle<50; cycle=cycle+1) begin
            #5;
            if (!rst) begin
                if (fault !== (retires == 1 && cycle >= retired_at+2) || halted !== 0)
                    $fatal(1, "wrong fault at cycle %0d", cycle);
                if (valid !== (cycle == 2) || fetch !== valid)
                    $fatal(1, "unexpected fetch at cycle %0d address %h", cycle, addr);
                if (valid) begin
                    if (addr !== UART-8 || id !== 255 || write !== 0) $fatal(1, "wrong request");
                    commands = commands+1;
                end
                if (response && take !== 1) $fatal(1, "missing response handshake");
                if (retire) begin
                    if (trap !== 0 || pc !== UART-8 || insn !== branch || next_pc !== UART)
                        $fatal(1, "wrong branch retirement");
                    retires = retires+1;
                    retired_at = cycle;
                end
            end
            clk = 1;
            #5 clk = 0;
            rst = 0;
            response = cycle == 2;
        end
        if (commands != 1 || retires != 1 || fault !== 1) $fatal(1, "incomplete branch");
        $display("PASS branch=%h commands=%0d retires=%0d fault=1", branch, commands, retires);
        $finish;
    end
endmodule

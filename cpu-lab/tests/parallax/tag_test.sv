// Replay a response after flush, before the cleared ROB slot is reallocated.
// The owner check must gate effects independently of the assertion monitor.
module tag_test;
    bit clk, rst;
    wire i_valid, d_valid, retire_valid, halted;
    wire [31:0] i_addr, retire_pc;
    reg [31:0] instruction;
    reg [31:0] canceled;
    bit issued, redirected, injected;
    integer cycle;
    always @* case (i_addr[4:2])
        0: instruction = 32'h02802c01;
        1: instruction = 32'h001c0425;
        2: instruction = 32'h54000800;
        3: instruction = 32'hfc020827;
        default: instruction = 32'h06488000;
    endcase

    Parallax dut(
        .clk(clk),.rst(rst),.i_ready(1'b1),.i_valid(i_valid),.i_addr(i_addr),
        .i_rsp_valid(i_valid),.i_rsp_data(instruction),.i_rsp_error(1'b0),
        .d_valid(d_valid),.d_ready(1'b1),.d_rsp_valid(1'b0),.d_rsp_data(32'b0),
        .d_rsp_error(1'b0),.retire_valid(retire_valid),.retire_pc(retire_pc),.halted(halted)
    );
    task tick;
        begin #3; clk=1; #3; clk=0; #2; end
    endtask
    initial begin
        rst=1; tick(); tick(); rst=0;
        for (cycle=0;cycle<100;cycle=cycle+1) begin
            #1;
            if (dut.issue && dut.xpc==32'h8000000c) begin
                canceled=dut.ids[dut.slot]; issued=1;
            end
            if (dut.recovery) redirected=1;
            if (!dut.recovery && redirected && !injected) begin
                if (!issued || dut.depth!==0 || dut.ids[canceled[3:0]]!==canceled)
                    $fatal(1,"did not reproduce residual ID");
                force dut.mv=1; force dut.mt=canceled; force dut.md=32'h98765432;
                #2;
                if (dut.wb!==0 || dut.forward!==0 || dut.wake!==0)
                    $fatal(1,"canceled tag leaked %h", canceled);
                tick();
                release dut.mv; release dut.mt; release dut.md;
                injected=1;
            end else begin
                if (retire_valid && retire_pc==32'h8000000c) $fatal(1,"wrong-path retirement");
                if (injected && halted) begin
                    $display("PASS stale tag %h rejected",canceled);
                    $finish;
                end
                tick();
            end
        end
        $fatal(1,"replay timeout");
    end
endmodule

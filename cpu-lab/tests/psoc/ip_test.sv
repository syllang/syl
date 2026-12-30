`timescale 1ns/1ps
module ip_test;
    reg clk_50M = 0, reset_btn = 1;
    wire clk, locked;
    always #10 clk_50M = !clk_50M;
    clk_wiz_0 pll(.clk_in1(clk_50M),.reset(reset_btn),.clk_out1(clk),.locked(locked));
    reg rst = 1, req_valid = 0, rsp_ready = 0, kill_valid = 0, stall = 0, flush = 0;
    wire req_ready, rsp_valid;
    reg [31:0] req_lhs, req_rhs, req_token, kill_token;
    wire [31:0] rsp_value, rsp_token;
    KillableMulLo dut(.*);
    realtime t;
    initial begin
        #200 reset_btn = 0;
        wait(locked); @(negedge clk); t=$realtime;
        repeat(30) @(negedge clk);
        if ($realtime-t < 199.9 || $realtime-t > 200.1) $fatal(1,"PLL ratio");
        rst=0; req_lhs=-7; req_rhs=19; req_token=341; req_valid=1;
        @(posedge clk); if (!req_ready) $fatal(1,"not ready");
        @(negedge clk); req_valid=0; req_lhs=3; req_rhs=5;
        repeat(5) begin
            if (rsp_valid) $fatal(1,"early");
            @(negedge clk);
        end
        repeat(4) begin
            if (rsp_valid !== 1 || rsp_value !== -133 || rsp_token !== 341) $fatal(1,"bad product");
            @(negedge clk);
        end
        rsp_ready=1; req_token=342; req_valid=1;
        @(negedge clk); req_valid=0;
        repeat(5) @(negedge clk);
        if (rsp_valid !== 1 || rsp_value !== 15 || rsp_token !== 342) $fatal(1,"turnover");
        req_token=343; req_valid=1;
        @(negedge clk); req_valid=0; kill_token=343; kill_valid=1;
        @(negedge clk); kill_valid=0;
        repeat(7) begin
            if (rsp_valid) $fatal(1,"killed product");
            @(negedge clk);
        end
        $display("PASS clock and multiplier"); $finish;
    end
    initial #50000 $fatal(1,"timeout");
endmodule

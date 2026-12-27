module Rv32PinsTest;
    reg clk = 0;
    reg rst = 1;
    wire tx, finished, passed;
    wire [7:0] gpio;
    reg expected_pass;
    reg [7:0] expected_gpio;

`ifdef YOSYS_NETLIST
    Rv32Pins dut(.*);
`else
    Rv32Pins #(.CLKS_PER_BIT(1)) dut(.*);
`endif
    always #1 clk = !clk;

    initial begin
        if (!$value$plusargs("pass=%h", expected_pass) ||
            !$value$plusargs("gpio=%h", expected_gpio))
            $fatal(1, "missing expected pin values");

        repeat (2) @(negedge clk);
        if ({tx, gpio, finished, passed} !== {1'b1, 8'h00, 2'b00})
            $fatal(1, "incorrect reset outputs");
        rst = 0;
        repeat (12000) begin
            @(negedge clk);
            if (^{tx, gpio, finished, passed} === 1'bx)
                $fatal(1, "unknown pin");
            if (passed && !finished)
                $fatal(1, "premature success");
            if (finished) begin
                repeat (8) begin
                    if ({tx, gpio, finished, passed} !== {1'b1, expected_gpio, 1'b1, expected_pass})
                        $fatal(1, "terminal pins gpio=%h finished=%b passed=%b", gpio, finished, passed);
                    @(negedge clk);
                end
                $display("PASS Rv32Pins gpio=%h passed=%b", gpio, passed);
                $finish;
            end
        end
        $fatal(1, "firmware timeout");
    end
endmodule

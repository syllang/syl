module Rv32PinsTest;
    reg clk = 0;
    reg rst = 1;
    wire tx, finished, passed;
    wire [7:0] gpio;
    reg expected_pass;
    reg [7:0] expected_gpio;
    localparam TEXT = "Syl RV32IM 00587354\n";
    localparam BYTES = $bits(TEXT) / 8;
    integer frames = 0;
    integer phase = 0;
    integer capture = 0;
    reg [7:0] sampled;

`ifdef YOSYS_NETLIST
    localparam DIVISOR = 104;
    Rv32Pins dut(.*);
`else
    localparam DIVISOR = 1;
    Rv32Pins #(.CLKS_PER_BIT(DIVISOR)) dut(.*);
`endif
    always #1 clk = !clk;

    // Observe every clock on the pin, including the synthesized divider.
    task check_uart;
        integer position;
        reg expected;
        begin
            if (phase != 0 || !tx) begin
                if (!expected_pass || frames >= BYTES)
                    $fatal(1, "unexpected UART frame");
                position = phase / DIVISOR;
                if (position == 0)
                    expected = 0;
                else if (position == 9)
                    expected = 1;
                else
                    expected = TEXT[8 * (BYTES - frames - 1) + position - 1];
                if (tx !== expected)
                    $fatal(1, "UART frame %d clock %d", frames, phase);
                if (capture && position >= 1 && position <= 8 && phase % DIVISOR == DIVISOR / 2)
                    sampled[position - 1] = tx;
                phase = phase + 1;
                if (phase == 10 * DIVISOR) begin
                    if (capture) $fwrite(capture, "%c", sampled);
                    frames = frames + 1;
                    phase = 0;
                end
            end
        end
    endtask

    initial begin
        if (!$value$plusargs("pass=%h", expected_pass) ||
            !$value$plusargs("gpio=%h", expected_gpio))
            $fatal(1, "missing expected pin values");
`ifdef YOSYS_NETLIST
        if ($test$plusargs("capture")) begin
            capture = $fopen("lowered-uart.bin", "wb");
            if (!capture) $fatal(1, "cannot open pin capture");
        end
`endif

        repeat (2) @(negedge clk);
        if ({tx, gpio, finished, passed} !== {1'b1, 8'h00, 2'b00})
            $fatal(1, "incorrect reset outputs");
        rst = 0;
        repeat (40000) begin
            @(negedge clk);
            if (^{tx, gpio, finished, passed} === 1'bx)
                $fatal(1, "unknown pin");
            if (passed && !finished)
                $fatal(1, "premature success");
            check_uart();
            if (finished) begin
                if (phase || frames != (expected_pass ? BYTES : 0))
                    $fatal(1, "incomplete UART output");
                repeat (8) begin
                    if ({tx, gpio, finished, passed} !== {1'b1, expected_gpio, 1'b1, expected_pass})
                        $fatal(1, "terminal pins gpio=%h finished=%b passed=%b", gpio, finished, passed);
                    @(negedge clk);
                end
                if (capture) $fclose(capture);
                $display("PASS Rv32Pins gpio=%h passed=%b frames=%0d clocks/bit=%0d",
                         gpio, passed, frames, DIVISOR);
                $finish;
            end
        end
        $fatal(1, "firmware timeout");
    end
endmodule

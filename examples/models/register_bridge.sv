// Keep one Icarus simulation alive for the entire Syl trace.
module RegisterBridge;
    logic clk, rst, en;
    logic [7:0] d;
    wire [7:0] q;
    logic [10:0] pins;
    VendorRegister dut (.clk(clk), .rst(rst), .en(en), .d(d), .q(q));

    initial begin
        $display("ready");
        $fflush();
        while ($fscanf(32'h8000_0000, "%b", pins) == 1) begin
            {clk, rst, en, d} = pins;
            #1; // Let nonblocking writes settle before replying.
            $display("%b", q);
            $fflush();
        end
        $finish(0);
    end
endmodule

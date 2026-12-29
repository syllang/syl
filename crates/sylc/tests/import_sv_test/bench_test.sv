module tb;
  reg clk=0, rst=0;
  reg signed [7:0] x = -17;
  wire signed [7:0] y;
  Top dut(.*);
  initial begin
    #1 clk = 1; #1 if (y !== 0) $fatal(1,"bad reset");
    clk = 0; rst=1;
    #1 clk = 1; #1 if (y !== -19) $fatal(1,"bad signed value");
    rst = 0; #1 if (y !== 0) $fatal(1,"asynchronous reset missing");
    $display("PASS");
  end
endmodule

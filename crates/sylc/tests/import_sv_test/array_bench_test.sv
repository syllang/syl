module tb;
  reg [31:0] samples = 32'h08040201;
  wire [31:0] result;
  reg [15:0] a = 16'h4321;
  wire [15:0] b;
  reg [63:0] c = 64'h123456789abcdef0;
  wire [63:0] d;
  Top dut(.*);
  initial begin
    #1;
    $display("result=%h b=%h d=%h", result, b, d);
    if (result !== 32'hf8fcfeff) $fatal(1, "bad result");
    if (a !== b) $fatal(1, "bad b");
    if (c !== d) $fatal(1, "bad d");
    $display("PASS");
  end
endmodule

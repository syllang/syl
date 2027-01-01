module mult_gen_0(input CLK, input signed [31:0] A, B, output signed [63:0] P);
  reg signed [63:0] stages [0:5];
  integer i;
  always @(posedge CLK) begin
    stages[0] <= A * B;
    for (i = 1; i < 6; i = i+1)
      stages[i] <= stages[i - 1];
  end
  assign P = stages[5];
endmodule

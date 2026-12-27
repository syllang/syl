module Vendor #(
  parameter int W = 6,
  parameter signed [3:0] BIAS = -1,
  parameter bit ENABLE = 1'b1
) (
  input wire clk, input wire rst_n,
  input logic signed [W-1:0] signal,
  output logic signed [W-1:0] result
);
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) result <= '0;
    else if (ENABLE) result <= signal + W'(BIAS);
  end
endmodule

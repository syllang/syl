module Vendor #(parameter int W=8) (
  input logic signed [W-1:0] samples [3:2][1:2],
  output wire signed [W-1:0] result [5:8],
  input bit [W-1:0] a [1:0],
  output bit [W-1:0] b [1:0],
  input int c [1:0],
  output int d [1:0]
);
  assign result[5] = -samples[2][1];
  assign result[6] = -samples[2][2];
  assign result[7] = -samples[3][1];
  assign result[8] = -samples[3][2];
  assign b[0] = a[0];
  assign b[1] = a[1];
  assign d[0] = c[0];
  assign d[1] = c[1];
endmodule

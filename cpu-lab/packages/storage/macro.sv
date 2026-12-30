// Portable replacement for the 16x32 synchronous, byte-enabled, 2R1W macro.
// No initialization. Both read ports see the old word on a collision.
module Sdp16x32x2(
    input wire clk, we,
    input wire [3:0] wa,
    input wire [31:0] wd,
    input wire [3:0] mask,
    input wire [1:0] re,
    input wire [7:0] ra,
    output reg [63:0] q
);
    reg [31:0] mem [0:15];
    integer b;
    always @(posedge clk) begin
        if (re[0]) q[31:0] <= mem[ra[3:0]];
        if (re[1]) q[63:32] <= mem[ra[7:4]];
        if (we)
            for (b = 0; b < 4; b = b + 1)
                if (mask[b]) mem[wa][b*8+:8] <= wd[b*8+:8];
    end
endmodule

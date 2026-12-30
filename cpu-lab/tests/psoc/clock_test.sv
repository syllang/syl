`timescale 1ns/1ps
// Nominal 3x ratio. Lock and phase are behavioral, with no jitter model.
module clk_wiz_0(input clk_in1, reset, output reg clk_out1=0, output reg locked=0);
    reg [2:0] history=0;
    always @(posedge clk_in1 or posedge reset) begin
        if (reset) begin history <= 0; locked <= 0; end
        else begin history <= {history[1:0],1'b1}; locked <= history[2]; end
    end
    always #3.333 clk_out1 = !clk_out1;
endmodule

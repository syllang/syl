// External implementation linked by the minimal_features example.
module VendorXor #(parameter W = 1) (
    input [W-1:0] a, b,
    output [W-1:0] y
);
    assign y = a ^ b;
endmodule

// Functional model for the non-debug MulEuPlugin. Not a vendor netlist.
module mult_gen_0(input CLK, input signed [31:0] A, B, output signed [63:0] P);
    reg signed [63:0] product [0:5];
    integer stage;
    always @(posedge CLK) begin
        product[0] <= A * B;
        for (stage = 1; stage < 6; stage = stage + 1)
            product[stage] <= product[stage-1];
    end
    assign P = product[5];
endmodule

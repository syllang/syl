// Unconstrained input word, strobes, LAST, gain and signed bias. Issue
// exactly one beat after reset. Check every lane after two rising edges.
module DmaPixelTest(
    input clk,
    input [36:0] payload,
    input [7:0] gain, bias,
    output ok
);
    reg [1:0] step = 0;
    reg [36:0] expected;
    wire [36:0] result;
    wire ready, valid;
    wire issue = step == 1;
    AdjustPixels dut(
        .clk(clk), .rst(step == 0), .gain(gain), .bias(bias),
        .up_valid(issue), .up_ready(ready), .up_payload(payload),
        .down_ready(1'b1), .down_valid(valid), .down_payload(result)
    );
    // Offset binary keeps the reference unsigned. Bias maps -128..127 to
    // 0..255. The result range shifts from 0..255 to 128..383 accordingly.
    function automatic [7:0] reference(
        input [7:0] pixel, multiplier, offset
    );
        reg [15:0] product;
        reg [9:0] shifted;
        begin
            product = pixel * multiplier;
            shifted = {1'b0, product[15:7]} + {9'b0, product[6]} +
                      {2'b0, !offset[7], offset[6:0]};
            reference = shifted < 128 ? 8'd0 : shifted >= 383 ? 8'd255 :
                        shifted[7:0] - 8'd128;
        end
    endfunction
    always @(posedge clk) begin
        step <= step + 1;
        if (issue) expected <= {
            reference(payload[36:29], gain, bias), reference(payload[28:21], gain, bias),
            reference(payload[20:13], gain, bias), reference(payload[12:5], gain, bias),
            payload[4:0]
        };
    end
    assign ok = (!issue || ready) && (valid == (step == 3)) && (!valid || result == expected);
endmodule

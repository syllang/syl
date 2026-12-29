// Probe all four register option combinations. Inputs other than the first
// reset edge are unconstrained, including requests during cancellation.
module StageHarness(input clk, valid, ready, cancel, drop, input [7:0] payload);
    reg rst = 1'b1;
    wire [10:0] plain, holding, collapsing, both;
    // Sample is {ready, cancel, valid, payload}. The fault restores the old
    // ready indication on the very edge that discards the resident word.
`ifdef MUTANT
    wire [2:0] fault = valid && ready && cancel && collapsing[8] ? 3'd1 : 3'd0;
`else
    wire [2:0] fault = 3'd0;
`endif
    PipelineProbe dut(
        .clk(clk), .rst(rst), .valid(valid), .payload(payload), .ready(ready), .cancel(cancel),
        .drop(drop), .fault(fault), .leak(1'b0), .stage_payload(8'b0), .stage_valid(1'b0),
        .stage_ready(1'b0), .stage_cancel(1'b0), .flush(1'b0),
        .plain(plain), .holding(holding), .collapsing(collapsing), .both(both));
    reg cancelled = 0;
    reg retried = 0;
    reg [7:0] retry_word;
    always @(posedge clk) begin
        rst <= 1'b0;
        cancelled <= !rst && valid && ready && cancel && plain[8] && !plain[10] && !plain[9];
        retry_word <= payload;
        retried <= cancelled && valid && ready && !cancel && plain[10] && payload == retry_word;
        cover(retried && plain[8] && ready && !cancel && plain[7:0] == retry_word);
    end
endmodule

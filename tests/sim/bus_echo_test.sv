// No target storage. Data and valid go straight through, and the target
// accepts a request exactly when its response can be consumed.
module BusEchoTest(
    input clk, rst, req_valid, rsp_ready,
    input [15:0] data,
    output req_ready, rsp_valid, err,
    output [15:0] result
);
    wire requested, ready;
    wire [15:0] payload;
    SimpleBusDecoder #(.N(1)) decoder (
        .clk(clk), .rst(rst), .bases(8'h00), .masks(8'h00),
        .up_addr(8'h00), .up_write(1'b1), .up_wdata(data), .up_wstrb(2'b11),
        .up_req_valid(req_valid), .up_req_ready(req_ready),
        .up_rsp_valid(rsp_valid), .up_rsp_ready(rsp_ready), .up_rdata(result), .up_err(err),
        .ports_addr(), .ports_write(), .ports_wdata(payload), .ports_wstrb(),
        .ports_req_valid(requested), .ports_req_ready(ready),
        .ports_rsp_valid(requested), .ports_rsp_ready(ready),
        .ports_rdata(payload), .ports_err(1'b0)
    );
endmodule

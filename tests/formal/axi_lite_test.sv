// Black-box safety properties for AxiLiteTarget. The scoreboard tracks
// accepted items on each AXI channel, one outstanding SimpleBus transaction,
// and parked AXI responses. Every cycle can stall or reset independently.
// No progress is assumed from the manager or the downstream target.
module AxiLiteTest #(
    parameter AW = 8, DW = 32
) (
    input clk, reset, respond,
    input [AW-1:0] ctrl_awaddr, ctrl_araddr,
    input [DW-1:0] ctrl_wdata, bus_rdata,
    input [DW/8-1:0] ctrl_wstrb,
    input [2:0] ctrl_awprot, ctrl_arprot,
    input ctrl_awvalid, ctrl_wvalid, ctrl_arvalid, ctrl_bready, ctrl_rready,
    input bus_req_ready, bus_err,
    output bad
);
    wire ctrl_awready, ctrl_arready, ctrl_wready, ctrl_bvalid, ctrl_rvalid;
    wire [1:0] ctrl_bresp, ctrl_rresp;
    wire [DW-1:0] ctrl_rdata, bus_wdata;
    wire [AW-1:0] bus_addr;
    wire [DW/8-1:0] bus_wstrb;
    wire bus_write, bus_req_valid, bus_rsp_ready;

    reg started = 0;
    wire rst = !started || reset;
    reg have_aw, have_w, have_ar;
    reg [AW-1:0] aw, ar;
    reg [DW/8-1:0] strobes;
    reg [DW-1:0] wr_data, rd_data;
    reg outstanding, writing;
    reg b_slot, r_slot, b_err, r_err;
    reg expect_request, expect_write;

    // The only target behavior imposed is that a response belongs to an
    // accepted request. The first opportunity is the request edge itself.
    wire issued = bus_req_valid && bus_req_ready;
    wire bus_rsp_valid = respond && (outstanding || issued);
    wire reply_write = outstanding ? writing : bus_write;
    AxiLiteTarget #(.ADDR_W(AW), .DATA_W(DW)) dut (.*);

    always @(posedge clk) begin
        started <= 1;
        if (rst) begin
            have_aw <= 0;
            have_w <= 0;
            have_ar <= 0;
            outstanding <= 0;
            b_slot <= 0;
            r_slot <= 0;
            expect_request <= 0;
        end else begin
            if (ctrl_awready && ctrl_awvalid) begin
                have_aw <= 1;
                aw <= ctrl_awaddr;
            end
            if (ctrl_wready && ctrl_wvalid) begin
                have_w <= 1;
                wr_data <= ctrl_wdata;
                strobes <= ctrl_wstrb;
            end
            if (ctrl_arready && ctrl_arvalid) begin
                have_ar <= 1;
                ar <= ctrl_araddr;
            end
            if (ctrl_bvalid && ctrl_bready) b_slot <= 0;
            if (ctrl_rvalid && ctrl_rready) r_slot <= 0;

            // Arbitration occupies one cycle. A stalled request owns the
            // bus until acceptance, even if a complete write arrives later.
            if (bus_req_valid) begin
                expect_request <= !bus_req_ready;
                expect_write <= bus_write;
            end else begin
                expect_request <= !outstanding && ((have_aw && have_w) || have_ar);
                expect_write <= have_aw && have_w;
            end
            if (issued) begin
                outstanding <= 1;
                writing <= bus_write;
                if (bus_write) begin
                    have_aw <= 0;
                    have_w <= 0;
                end else have_ar <= 0;
            end
            if (bus_rsp_valid && bus_rsp_ready) begin
                outstanding <= 0;
                if (reply_write) begin
                    b_slot <= 1;
                    b_err <= bus_err;
                end else begin
                    r_slot <= 1;
                    r_err <= bus_err;
                    rd_data <= bus_err ? 0 : bus_rdata;
                end
            end
        end
    end

    wire quiet = !(ctrl_awready || ctrl_wready || ctrl_arready ||
                   ctrl_bvalid || ctrl_rvalid || bus_req_valid || bus_rsp_ready);
    wire write_busy = b_slot || (outstanding && writing);
    wire read_busy = r_slot || (outstanding && !writing);
    wire ready_ok = ctrl_awready == !(have_aw || write_busy) &&
                    ctrl_wready == !(have_w || write_busy) &&
                    ctrl_arready == !(have_ar || read_busy);
    wire response_ok = ctrl_bvalid == b_slot && ctrl_rvalid == r_slot &&
                       (!b_slot || ctrl_bresp == (b_err ? 2 : 0)) &&
                       (!r_slot || (ctrl_rresp == (r_err ? 2 : 0) && ctrl_rdata == rd_data));
    wire write_ok = !write_busy && have_aw && have_w && bus_addr == aw &&
                    bus_wdata == wr_data && bus_wstrb == strobes;
    wire read_ok = !read_busy && have_ar && bus_addr == ar && !bus_wdata && !bus_wstrb;
    wire request_ok = bus_rsp_ready == (outstanding || bus_req_valid) &&
                      bus_req_valid == expect_request &&
                      (!bus_req_valid || (!outstanding && bus_write == expect_write &&
                                          (bus_write ? write_ok : read_ok)));
    assign bad = rst ? !quiet : !(ready_ok && request_ok && response_ok);

    // A constructive reachability check keeps a permanently idle harness
    // from passing. Hold one response, complete the other with zero latency,
    // then retire both together with distinct status codes.
    reg instant;
    always @(posedge clk) instant <= !rst && issued && bus_rsp_valid && bus_rsp_ready;
    (* keep *) wire exercised = !rst && instant && ctrl_bvalid && ctrl_bready &&
                                ctrl_rvalid && ctrl_rready && ctrl_bresp != ctrl_rresp;
endmodule

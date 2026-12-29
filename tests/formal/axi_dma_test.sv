// Safety monitor for the single-ID, one-burst-at-a-time DmaEngine.
// Force one reset edge. Every later input is arbitrary, including stall
// lengths, malformed RLAST, invalid responses, resets and start attempts.
// No fairness assumption and no claim of eventual completion.
module AxiDmaTest(
    input clk, reset, start,
    input [111:0] job,
    input bus_arready, bus_rvalid, bus_rlast,
    input [31:0] bus_rdata,
    input [1:0] bus_rresp,
    input bus_awready, bus_wready, bus_bvalid,
    input [1:0] bus_bresp,
    output bad
);
    reg started = 0;
    wire rst = !started || reset;
    wire busy, done, error, rejected;
    wire [34:0] fault;
    wire [31:0] completed;
    wire bus_arvalid, bus_rready, bus_awvalid, bus_wvalid, bus_wlast, bus_bready;
    wire [31:0] bus_araddr, bus_awaddr, bus_wdata;
    wire [7:0] bus_arlen, bus_awlen;
    wire [2:0] bus_arsize, bus_awsize, bus_arprot, bus_awprot;
    wire [1:0] bus_arburst, bus_awburst;
    wire [3:0] bus_wstrb;
    DmaEngine dut(.*);

    wire ar = bus_arvalid && bus_arready;
    wire r = bus_rvalid && bus_rready;
    wire aw = bus_awvalid && bus_awready;
    wire w = bus_wvalid && bus_wready;
    wire b = bus_bvalid && bus_bready;

    // Only a read burst of exactly the announced length with every RRESP
    // successful can authorize AW or W. Count remaining beats down from LEN.
    reg reading, failed;
    reg [3:0] length, left;
    wire wrong = bus_rresp != 0 || bus_rlast != (left == 0);
    wire release_write = r && bus_rlast && !failed && !wrong;
    reg writing, need_aw, need_w;
    reg [3:0] written;
    reg [1:0] pipeline;
    reg submitted, denied, failed_end, committed;
    always @(posedge clk) begin
        started <= 1;
        if (rst) begin
            reading <= 0;
            writing <= 0;
            need_aw <= 0;
            need_w <= 0;
            pipeline <= 0;
            submitted <= 0;
            denied <= 0;
            failed_end <= 0;
            committed <= 0;
        end else begin
            submitted <= start && !busy;
            denied <= start && busy;
            failed_end <= (r && bus_rlast && (failed || wrong)) || (b && bus_bresp != 0);
            committed <= b && bus_bresp == 0;
            if (ar) begin
                reading <= 1;
                failed <= 0;
                length <= bus_arlen[3:0];
                left <= bus_arlen[3:0];
            end
            if (r) begin
                reading <= !bus_rlast;
                failed <= failed || wrong;
                if (left != 0) left <= left - 1;
            end
            if (release_write) begin
                writing <= 1;
                need_aw <= 1;
                need_w <= 1;
                written <= 0;
            end
            pipeline <= {pipeline[0], need_w};
            if (aw) need_aw <= 0;
            if (w) begin
                written <= written + 1;
                if (bus_wlast) need_w <= 0;
            end
            if (b) writing <= 0;
        end
    end

    // Check the offer every cycle, including all cycles after a stall.
    reg hold_ar, hold_aw, hold_w;
    reg [39:0] offered_ar, offered_aw;
    reg [36:0] offered_w;
    always @(posedge clk) begin
        hold_ar <= !rst && bus_arvalid && !bus_arready;
        hold_aw <= !rst && bus_awvalid && !bus_awready;
        hold_w <= !rst && bus_wvalid && !bus_wready;
        offered_ar <= {bus_araddr, bus_arlen};
        offered_aw <= {bus_awaddr, bus_awlen};
        offered_w <= {bus_wdata, bus_wstrb, bus_wlast};
    end
    wire stable = (!hold_ar || (bus_arvalid && offered_ar == {bus_araddr, bus_arlen})) &&
                  (!hold_aw || (bus_awvalid && offered_aw == {bus_awaddr, bus_awlen})) &&
                  (!hold_w || (bus_wvalid && offered_w == {bus_wdata, bus_wstrb, bus_wlast}));
    wire ar_ok = !bus_arvalid || (!reading && !writing && bus_araddr[1:0] == 0 &&
                 bus_arlen < 16 && bus_arsize == 2 && bus_arburst == 1 && bus_arprot == 2 &&
                 {1'b0, bus_araddr[11:2]} + {3'd0, bus_arlen} < 11'd1024);
    wire aw_ok = bus_awvalid == need_aw && (!bus_awvalid || (bus_awaddr[1:0] == 0 &&
                 bus_awlen == {4'd0, length} && bus_awsize == 2 && bus_awburst == 1 && bus_awprot == 2 &&
                 {1'b0, bus_awaddr[11:2]} + {3'd0, bus_awlen} < 11'd1024));
    wire mask_ok = bus_wstrb == 15 || (bus_wlast &&
                   (bus_wstrb == 1 || bus_wstrb == 3 || bus_wstrb == 7));
    wire zero_tail = (bus_wstrb[1] || bus_wdata[15:8] == 0) &&
                     (bus_wstrb[2] || bus_wdata[23:16] == 0) &&
                     (bus_wstrb[3] || bus_wdata[31:24] == 0);
    wire w_ok = bus_wvalid == (need_w && pipeline[1]) &&
                (!bus_wvalid || (bus_wlast == (written == length) && mask_ok && zero_tail));
    wire channels_ok = bus_rready == reading && bus_bready == (writing && !need_aw && !need_w) &&
                       busy == (reading || writing || bus_arvalid);
    wire status_ok = rejected == denied &&
                     (!bus_arvalid || submitted || committed || hold_ar) &&
                     error == (failed_end || (submitted && !bus_arvalid)) &&
                     done == (committed && !bus_arvalid) &&
                     (!error || (!done && !busy && fault[34:32] != 0)) &&
                     (!done || (!busy && fault[34:32] == 0));
    wire quiet = !(bus_arvalid || bus_awvalid || bus_wvalid || bus_bready || bus_rready);
    assign bad = rst ? !quiet : !(ar_ok && aw_ok && w_ok && channels_ok && status_ok && stable);

    // Reachability witnesses guard against a checker that never issues work.
    reg stalled_tail, data_first, waited_for_b, drained;
    always @(posedge clk) begin
        if (rst || release_write) begin
            stalled_tail <= 0;
            data_first <= 0;
            waited_for_b <= 0;
        end else begin
            if (bus_wvalid && bus_wlast && !bus_wready && bus_wstrb == 3) stalled_tail <= 1;
            if (w && bus_wlast && need_aw && !aw) data_first <= 1;
            if (bus_bready && !bus_bvalid) waited_for_b <= 1;
        end
        drained <= !rst && r && bus_rlast && failed;
    end
    // These constraints are used only by SAT witness search. The PDR
    // proof checks the single bad output without constraining any inputs.
    (* keep *) wire legal = (!start || (!rst && !busy)) &&
        (!bus_rvalid || (!rst && reading && bus_rresp != 1 && bus_rlast == (left == 0))) &&
        (!bus_bvalid || (bus_bready && bus_bresp != 1));
    (* keep *) wire exercised = !rst && done && completed == 6 && length == 1 &&
                                stalled_tail && data_first && waited_for_b;
    (* keep *) wire exercised_error = !rst && error && fault[34:32] == 5 && drained;
endmodule

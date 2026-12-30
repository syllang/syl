module Check(input clk, req_valid, rsp_ready, kill_valid, stall, flush,
    input [31:0] req_token, kill_token, req_lhs, req_rhs);
    reg rst = 1;
    always @(posedge clk) rst <= 0;
    wire req_ready, rsp_valid;
    wire [31:0] rsp_token, rsp_value;
    KillableMulLo dut(.*);
    localparam N = `LATENCY;
    reg [N-1:0] valid;
    reg [31:0] tag [0:N-1];
    reg [31:0] product [0:N-1];
    wire [N-1:0] live;
    wire advance = !stall && (!live[N-1] || rsp_ready);
    wire admit = !kill_valid || req_token != kill_token;
    for (genvar i = 0; i < N; i=i+1) begin
        assign live[i] = valid[i] && !(kill_valid && kill_token == tag[i]);
`ifdef LEGAL_HOST
        // Cover traces are also fed into the public host scoreboard.
        always @(posedge clk) if (!rst && valid[i] && req_valid)
            assume(req_token != tag[i]);
`endif
        always @(posedge clk) begin
            if (rst || flush) valid[i] <= 0;
            else if (!advance) valid[i] <= live[i] && !(i == N-1 && rsp_ready);
            else if (i == 0) begin
                valid[i] <= req_valid && admit;
                tag[i] <= req_token;
                product[i] <= req_lhs * req_rhs;
            end else begin
                valid[i] <= live[i-1];
                tag[i] <= tag[i-1];
                product[i] <= product[i-1];
            end
        end
    end
    always @(posedge clk) begin
        assert(req_ready == (!rst && !flush && advance && admit));
        assert(rsp_valid == (!rst && !flush && live[N-1]));
        if (rsp_valid) begin
            assert(rsp_token == tag[N-1]);
            assert(rsp_value == product[N-1]);
        end
        if (!rst) begin
            cover(!flush && stall && valid[N-1] && !live[N-1]);
            cover(rsp_valid && rsp_ready && stall);
            cover(rsp_valid && rsp_ready && req_valid && req_ready);
            cover(&valid && flush);
        end
    end
endmodule

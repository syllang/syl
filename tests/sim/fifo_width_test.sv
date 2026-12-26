// Keep the count and address independently parameterized across the
// unsized integer boundary. Two passes also check the explicit wrap at 5.
module FifoWidthTest #(parameter ADDR_W = 3, CNT_W = 4);
    reg clk = 0, rst = 1, push = 0, pop = 0;
    reg [7:0] data = 0;
    wire [7:0] head;
    wire [CNT_W-1:0] count;
    wire full, empty;
    SyncFifo #(.T_WIDTH(8), .DEPTH(6), .ADDR_W(ADDR_W), .CNT_W(CNT_W)) fifo (
        .clk(clk), .rst(rst), .push(push), .pop(pop), .wdata(data),
        .rdata(head), .full(full), .empty(empty), .count(count)
    );
    task tick;
        begin #1 clk = 1; #1 clk = 0; end
    endtask
    integer i, pass;
    initial begin
        tick();
        rst = 0;
        for (pass = 0; pass < 2; pass = pass + 1) begin
            push = 1; pop = 0;
            for (i = 0; i < 6; i = i + 1) begin
                data = 8 * pass + i;
                tick();
            end
            if (full !== 1 || count !== 6) $fatal(1, "fill failed");
            push = 0; pop = 1;
            for (i = 0; i < 6; i = i + 1) begin
                if (head !== 8 * pass + i) $fatal(1, "incorrect head");
                tick();
            end
            if (empty !== 1 || count !== 0) $fatal(1, "drain failed");
        end
    end
endmodule

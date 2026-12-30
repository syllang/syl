// Independent direct row selection. Packed row zero is least significant.
module RowReference #(
    parameter N = 3, A = 2, W = 2, POLICY = 0
) (
    input [N*W-1:0] old_rows,
    input en0, input [A-1:0] addr0, input [W-1:0] data0, mask0,
    input en1, input [A-1:0] addr1, input [W-1:0] data1, mask1,
    output [N*W-1:0] new_rows, output conflict, oob0, oob1
);
    wire [N-1:0] matched0, matched1, failed;
    for (genvar i = 0; i < N; i++) begin
        assign matched0[i] = (addr0 == i);
        assign matched1[i] = (addr1 == i);
        wire a = en0 && matched0[i];
        wire b = en1 && matched1[i];
        assign failed[i] = a && b &&
            (POLICY == 0 || (POLICY == 2 && |(mask1 & mask0)));
        for (genvar j = 0; j < W; j++) begin
            wire previous = old_rows[i*W+j];
            wire low = (b && mask1[j] && (POLICY != 1 || !a)) ? data1[j] : previous;
            wire merged = (a && mask0[j]) ? data0[j] : low;
            assign new_rows[i*W+j] = failed[i] ? previous : merged;
        end
    end
    assign conflict = |failed;
    assign oob0 = en0 && !(|matched0);
    assign oob1 = en1 && !(|matched1);
endmodule

`ifndef YOSYS
module Compare #(
    parameter N = 3, A = 2, W = 2, POLICY = 0
);
    reg [N*W-1:0] old_rows;
    reg en0, en1;
    reg [A-1:0] addr0, addr1;
    reg [W-1:0] data0, mask0, data1, mask1;
    wire [N*W-1:0] new_rows, expected;
    wire conflict, oob0, oob1, collision, fault0, fault1;
    IndexedUpdate dut(.*);
    RowReference #(N,A,W,POLICY) gold(
        .new_rows(expected), .conflict(collision), .oob0(fault0), .oob1(fault1), .*);
    integer fd, step;
    initial begin
        fd = $fopen("stimulus_test.txt", "r");
        if (!fd) $fatal(1, "missing stimulus");
        step = 0;
        while ($fscanf(fd, "%b %b %b %b %b %b %b %b %b\n",
                old_rows, en0, addr0, data0, mask0, en1, addr1, data1, mask1) == 9) begin
            #1;
            if ({new_rows, conflict, oob0, oob1} !== {expected, collision, fault0, fault1})
                $fatal(1, "row mismatch at step %0d", step);
            $display("%b %b %b %b", new_rows, conflict, oob0, oob1);
            step = step + 1;
        end
        $fclose(fd);
    end
endmodule
`endif

// Exercise both cells from the emitted V1 package, without inspecting internal state.
module test_geometry;
    localparam X = `XLEN;
    reg clk = 0, rst = 1, write = 0, invalidate = 0;
    reg [X-1:0] p, lookup, following, resolved;
    reg [31:0] word;
    wire predict, found, neighbor_ok;
    wire [X-1:0] destination;
    wire [31:0] data, neighbor;
    Predictor #(.X(X), .PREDICT(1)) pred(.clk(clk), .rst(rst), .p(p), .sequential(p),
        .advance(write), .control(write), .taken(write), .resolved(resolved),
        .invalidate(invalidate), .predict(predict), .destination(destination));
    InstructionSource #(.X(X), .CACHE(1)) src(.clk(clk), .rst(rst), .lookup(lookup), .following(following),
        .fill(write), .word(word), .invalidate(invalidate), .found(found),
        .data(data), .neighbor_ok(neighbor_ok), .neighbor(neighbor));

    task tick;
        begin #1 clk = 1; #1 clk = 0; #1; end
    endtask

    task probe(input integer pred_slot, input integer src_slot, input bit conflict);
        begin
            rst = 1;
            tick();
            rst = 0;
            p = 0; lookup = 0; following = 0;
            resolved = 32; word = 11;
            write = 1;
            tick();
            p = 2 * pred_slot; lookup = 4 * src_slot;
            resolved = 48; word = 22;
            tick();
            write = 0;
            if (predict !== 1 || destination !== 48 || found !== 1 || data !== 22)
                $fatal(1, "new entry missing");
            if (neighbor_ok !== !conflict || (!conflict && neighbor !== 11))
                $fatal(1, "following tag/data mismatch");
            following = lookup; p = 0; lookup = 0; #1;
            if (predict !== !conflict || found !== !conflict)
                $fatal(1, "unexpected aliasing");
            if (!conflict && (destination !== 32 || data !== 11))
                $fatal(1, "old entry corrupted");
            if (neighbor_ok !== 1 || neighbor !== 22)
                $fatal(1, "following does not match lookup");
            p = 2 * pred_slot; lookup = following;
            invalidate = 1; write = 1;
            tick();
            invalidate = 0; write = 0; #1;
            if ({predict, found, neighbor_ok} !== 3'b000)
                $fatal(1, "invalidate lost to fill");
        end
    endtask

    initial begin
        probe(`P_DEPTH - 1, `S_DEPTH - 1, 0);
        probe(`P_DEPTH, `S_DEPTH, 1);
        $display("PASS X=%0d predictor=%0d source=%0d", X, `P_DEPTH, `S_DEPTH);
        $finish;
    end
endmodule

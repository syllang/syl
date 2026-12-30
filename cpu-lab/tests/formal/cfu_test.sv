module Check(input clk, valid, kill, permit, local_reset, cmd_ready, respond, out_ready,
    input [1:0] tag, input [31:0] lhs, rhs);
    reg rst = 1;
    always @(posedge clk) rst <= 0;
    wire ready, busy, out_valid, cmd_valid, drained;
    wire [1:0] out_tag, cmd_tag;
    wire [31:0] result, cmd_lhs, cmd_rhs, count;
    CountCfu dut(.*);

    localparam EMPTY = 0, SPEC = 1, BLOCKED = 2, PENDING = 3, DONE = 4;
    reg [2:0] debt;
    reg discard;
    reg [1:0] id;
    reg [31:0] a, b, effects;
    wire abort = local_reset || kill;
    wire drop = discard || local_reset;
    wire issue = debt == BLOCKED || (debt == SPEC && permit && !abort);
    wire send = issue && cmd_ready;
    wire reply = debt == DONE || ((send || debt == PENDING) && respond);
    wire [31:0] total = effects + send;
    always @(posedge clk) begin
        if (rst) begin
            debt <= EMPTY;
            discard <= 0;
            effects <= 0;
        end else begin
            assert(ready == (debt == EMPTY && !abort));
            assert(busy == (debt != EMPTY));
            assert(count == effects);
            assert(cmd_valid == issue);
            if (cmd_valid) assert({cmd_tag,cmd_lhs,cmd_rhs} == {id,a,b});
            assert(drained == (reply && drop));
            assert(out_valid == (reply && !drop));
            if (out_valid) begin
                assert(out_tag == id);
                assert(result == (a+b+total));
            end

            if (local_reset && debt <= SPEC || reply && drop) effects <= 0;
            else effects <= total;
            discard <= debt >= BLOCKED && drop && !reply;
            if (reply) debt <= drop || out_ready ? EMPTY : DONE;
            else if (send) debt <= PENDING;
            else if (issue) debt <= BLOCKED;
            else if (debt == SPEC && abort) debt <= EMPTY;
            else if (debt == EMPTY && valid && !abort) begin
                debt <= SPEC;
                id <= tag;
                a <= lhs;
                b <= rhs;
            end
            cover(cmd_valid && cmd_ready && respond && out_valid && out_ready);
            cover(debt == BLOCKED && kill && send);
            cover(discard && drained && !local_reset);
            cover(debt == DONE && local_reset && drained);
            cover(count == 2 && out_valid);
        end
    end
endmodule

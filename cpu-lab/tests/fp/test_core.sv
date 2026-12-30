module test_core;
    localparam X = `XLEN;
    reg clk = 0, rst = 1;
    reg [31:0] rom [0:255];
    reg [63:0] mem [0:7];
    wire [X-1:0] pc, data, ia, da, wd, status, reason, badaddr;
    wire [31:0] insn;
    wire [4:0] rd, fp_flags;
    wire [2:0] frm;
    wire [1:0] ds;
    wire iv, dv, dw, retire, trap, fp_dirty;
    integer cycle = 0, step = 0, traps = 0, writes = 0, stalled = 0;
    wire ir = cycle % 3 != 1;
    wire dr = cycle % 4 == 0;
    wire dfault = da == 1056;
    wire [X-1:0] rdata = dfault ? 0 : mem[da[5:3]][X-1:0];

    FpV1 cpu(.clk(clk), .rst(rst), .boot({X{1'b0}}),
        .iv(iv), .ia(ia), .ir(ir), .idata(rom[ia[9:2]]), .ifault(1'b0),
        .dv(dv), .da(da), .dw(dw), .ds(ds), .wd(wd), .dr(dr), .rdata(rdata), .dfault(dfault),
        .retire(retire), .pc(pc), .insn(insn), .rd(rd), .data(data),
        .trap(trap), .reason(reason), .badaddr(badaddr),
        .status(status), .frm(frm), .fp_flags(fp_flags), .fp_dirty(fp_dirty));

    task automatic verify(input [63:0] expected);
        if (data !== expected[X-1:0])
            $fatal(1, "step %0d pc=%h x10=%h expected %h", step, pc, data, expected);
    endtask

    initial begin
        $readmemh("test_program.hex", rom);
        repeat (2) begin #5 clk = 1; #5 clk = 0; end
        rst = 0;
        repeat (2000) begin
            #5;
            if (trap) begin
                $display("trap pc=%h reason=%h badaddr=%h",pc,reason,badaddr);
                if (retire || fp_dirty || fp_flags != 0) $fatal(1,"fault changed state");
                case (traps)
                    0,1: if (reason !== 2) $fatal(1,"expected illegal instruction");
                    2: if (reason !== 4 || badaddr !== 1026) $fatal(1,"misaligned");
                    3: if (reason !== 5 || badaddr !== 1056) $fatal(1,"access fault");
                    default: $fatal(1,"extra trap");
                endcase
                traps = traps+1;
            end
            if (dv && !dr) begin
                if (retire || fp_dirty || fp_flags != 0) $fatal(1,"stall changed state");
                stalled = stalled+1;
            end
            if (dv && dr && dw) begin
                if (!retire || dfault) $fatal(1,"uncommitted store");
                if (writes == 0) begin
                    if (da !== 1024 || ds !== 2 || wd !== 'h3eaaaaab) $fatal(1,"fsw");
                end else begin
`ifdef DOUBLE
                    if (da !== 1032 || ds !== 3 || wd !== 64'h4028000000000000) $fatal(1,"c.fsd");
`else
                    if (da !== 1032 || ds !== 2 || wd !== 'h40400000) $fatal(1,"c.fsw");
`endif
                end
                mem[da[5:3]] <= wd;
                writes = writes+1;
            end
            if (retire && rd == 10) begin
                if (status[14:13] !== 3 || !status[X-1]) $fatal(1,"FS Dirty or SD missing");
                case (step)
                    0: verify('h3eaaaaaa);
                    1: verify('h3eaaaaab);
                    2: verify('h79);
                    3: verify('h60);
                    4: verify('h3f800000);
                    5: verify('h3eaaaaab);
`ifdef DOUBLE
                    6: verify(64'h4028000000000000);
                    7: verify(3);
                    8: verify(777);
`else
                    6: verify(X == 32 ? 3 : 777);
                    7: verify(777);
`endif
                    default: $fatal(1,"unexpected x10 write");
                endcase
                step = step+1;
                if (data == 777) begin
                    if (traps != 4 || stalled == 0 || frm !== 0) $fatal(1,"incomplete coverage");
`ifdef DOUBLE
                    if (writes != 2) $fatal(1,"store count");
`else
                    if (writes != (X == 32 ? 2 : 1)) $fatal(1,"store count");
`endif
                    $display("PASS RV%0d, %0d cycles, %0d traps, %0d wait cycles", X, cycle, traps, stalled);
                    $finish;
                end
            end
            clk = 1;
            #5 clk = 0;
            cycle = cycle + 1;
        end
        $fatal(1,"timeout pc=%h",pc);
    end
endmodule

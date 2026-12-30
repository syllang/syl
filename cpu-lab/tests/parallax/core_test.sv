module core_test;
    bit clk, rst;
    bit i_ready, i_rsp_valid, i_rsp_error, d_ready, d_rsp_valid, d_rsp_error;
    reg [31:0] i_rsp_data, d_rsp_data;
    wire i_valid, d_valid, d_write, retire_valid, halted;
    wire [31:0] i_addr, d_addr, d_wdata, retire_pc, retire_insn, retire_data, retire_next;
    wire [3:0] d_mask, retire_fault;
    wire [4:0] retire_rd;
    Parallax dut(.*);
    reg [31:0] ram [0:8191];
    reg [31:0] ia, da, dw, random_word;
    reg [3:0] mask;
    bit write, ir, dr, istall, dstall;
    reg [31:0] held_i;
    reg [68:0] held_d;
    integer n, cycle, count, delay_i, delay_d, seed, goal, inject, k;
    integer hits, misses, max_depth, mul, collisions, bypass, predictions;
    integer lq_peak=0, sq_peak=0, drained=0, posted_flush=0;
`ifdef PIPED
    `define QUEUE dut.gen_if_1.PipedLsu_0_inst.QueueLsu_0_inst
`else
    `define QUEUE dut.gen_if_1_else.QueueLsu_0_inst
`endif
    wire [5:0] lq = `QUEUE.used;
    wire [4:0] sq = `QUEUE.Lsu_0_inst.used;
    wire [4:0] posted = `QUEUE.Lsu_0_inst.committed;
    task tick;
        begin #4; clk = 1; #4; clk = 0; #2; end
    endtask
    initial begin
        if (!$value$plusargs("words=%d", count) || !$value$plusargs("seed=%d", seed) ||
            !$value$plusargs("goal=%d", goal) || !$value$plusargs("inject=%d", inject))
            $fatal(1, "missing arguments");
        for (n=0;n<8192;n=n+1) ram[n]=0;
        $readmemh("image.hex", ram, 0, count-1);
        hits=0; misses=0; max_depth=0; mul=0; collisions=0; bypass=0; predictions=0;
        rst=1; tick(); tick(); rst=0;
        for (cycle=0;cycle<50000;cycle=cycle+1) begin
            random_word=$random(seed);
            i_ready=!ir && (random_word[1:0]!=0);
            d_ready=!dr && (random_word[3:2]!=0);
            #1;
            if (istall && {i_valid,i_addr} !== {1'b1,held_i}) $fatal(1,"lost i request");
            if (dstall && {d_valid,d_addr,d_write,d_wdata,d_mask} !== {1'b1,held_d})
                $fatal(1,"lost d request");
            istall=i_valid && !i_ready; held_i=i_addr;
            dstall=d_valid && !d_ready; held_d={d_addr,d_write,d_wdata,d_mask};
            if (i_valid && i_ready) begin
                ia=i_addr; ir=1; delay_i=random_word[5:4];
            end
            if (d_valid && d_ready) begin
                da=d_addr; dw=d_wdata; write=d_write; mask=d_mask; dr=1;
                delay_d=inject==6 ? 128 : random_word[8:6];
                if (da[31:15] !== 17'h10000 || da[1:0] != 0)
                    $fatal(1,"unexpected device access %h",da);
            end
            i_rsp_valid=ir && delay_i==0;
            d_rsp_valid=dr && delay_d==0;
            i_rsp_data=ram[ia[14:2]];
            i_rsp_error=(inject==4 && ia==32'h80000008);
            d_rsp_data=ram[da[14:2]];
            d_rsp_error=inject==5;
            #1;
            if ($test$plusargs("events")) begin
                if (dut.issue)
                    $display("ISSUE %0d %08h %08h %08h %0d %0d %08h %08h",
                        cycle,dut.ids[dut.slot],dut.xpc,dut.xword,dut.x_p,dut.x_q,dut.a,dut.b);
                if (dut.wb)
                    $display("WB %0d %08h %0d %08h %b",cycle,dut.tag,dut.wp,dut.data,dut.forward);
            end
            if ($test$plusargs("replay"))
                $display("BUS %b %b %08h %b %b %b %08h %b %b %08h %b %08h %b %08h %x %b %b",
                    i_ready,i_rsp_valid,i_rsp_valid ? i_rsp_data : 0,i_rsp_error,
                    d_ready,d_rsp_valid,d_rsp_valid ? d_rsp_data : 0,d_rsp_error,
                    i_valid,i_addr,d_valid,d_addr,d_write,d_wdata,d_mask,retire_valid,halted);
            if (lq>lq_peak) lq_peak=lq;
            if (sq>sq_peak) sq_peak=sq;
            if (dut.drained) drained=drained+1;
            if (dut.recovery && posted!=0) posted_flush=posted_flush+1;
            if (dut.cache_hit) hits=hits+1;
            if (dut.cache_miss) misses=misses+1;
            if (dut.depth>max_depth) max_depth=dut.depth;
            if (dut.mv) mul=mul+1;
            if (dut.mv && dut.lv) collisions=collisions+1;
            if (dut.issue && dut.slot!=dut.head && !dut.completed[dut.head]) bypass=bypass+1;
            if (dut.dispatch && dut.prediction!=dut.pc+4) predictions=predictions+1;
            if (dut.recovery) $display("FLUSH %0d %08h",cycle,dut.resume);
            if (retire_valid && goal!=0) begin
                $display("COMMIT %0d %08h %08h %0d %08h %08h %0d",cycle,retire_pc,retire_insn,
                    retire_rd,retire_data,retire_next,retire_fault);
                goal=goal-1;
            end
            if (halted || (goal==0 && dut.drained_all)) begin
                $display("STATS %0d %0d %0d %0d %0d %0d %0d %0d %0d %0d %0d",hits,misses,max_depth,mul,collisions,bypass,predictions,lq_peak,sq_peak,drained,posted_flush);
                $finish;
            end
            tick();
            if (i_rsp_valid) ir=0;
            if (d_rsp_valid) begin
                dr=0;
                if (write && !d_rsp_error) begin
                    $display("STORE %0d %08h %x %08h",cycle,da,mask,dw);
                    for (k=0;k<4;k=k+1)
                        if (mask[k]) ram[da[14:2]][8*k+:8]=dw[8*k+:8];
                end
            end
            if (ir) delay_i=delay_i-1;
            if (dr) delay_d=delay_d-1;
        end
        $fatal(1,"timeout");
    end
endmodule

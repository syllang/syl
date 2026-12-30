module fetch_test;
    bit clk, rst, advance, redirect, stop, train, taken, i_ready, i_rsp_valid, i_rsp_error;
    reg [31:0] target, branch_pc, actual_pc, i_rsp_data;
    wire i_valid, valid, fetch_error, cache_hit, cache_miss;
    wire [31:0] i_addr, pc, insn, predicted_pc;
    localparam [31:0] A=32'h80000000, B=A+1024, C=A+2048;
    LaFetch dut(.*);

    task tick;
        begin #3; clk=1; #3; clk=0; #2; end
    endtask
    task redirect_to(input [31:0] address);
        begin
            redirect=1; target=address; tick();
            redirect=0; #1;
        end
    endtask
    task fetch(input [31:0] address, input bit hit, input integer bad_slot);
        integer i;
        begin
            redirect_to(address);
            if ({cache_hit,cache_miss} !== {hit,!hit}) $fatal(1,"replacement error %h",address);
            tick();
            if (!hit) begin
                i_ready=1; i_rsp_valid=1;
                for (i=0;i<4;i=i+1) begin
                    if (!i_valid || i_addr !== (address & ~15)+i*4)
                        $fatal(1,"bad refill beat %h",i_addr);
                    i_rsp_data=i_addr ^ 32'hffffaaaa;
                    i_rsp_error=i==bad_slot;
                    tick();
                end
                i_ready=0; i_rsp_valid=0; i_rsp_error=0;
            end
            if ({valid,pc,insn} !== {1'b1,address,address ^ 32'hffffaaaa})
                $fatal(1,"bad fetched group %h",address);
            if (fetch_error !== (address[3:2]==bad_slot)) $fatal(1,"wrong fault slot");
        end
    endtask
    integer j;
    initial begin
        rst=1; tick(); rst=0;
        fetch(A,0,-1);
        advance=1;
        for (j=0;j<4;j=j+1) begin
            if (!valid || pc !== A+j*4 || insn !== ((A+j*4)^32'hffffaaaa))
                $fatal(1,"lost fetch slot %d",j);
            tick();
        end
        advance=0;
        fetch(B,0,-1);
        fetch(A+12,1,-1);
        fetch(C,0,-1);
        fetch(A,1,-1);
        fetch(B,0,-1);
        // A failed line still reports per-word errors, but cannot be hit.
        fetch(A+24,0,2);
        fetch(A+16,0,-1);
        fetch(A+24,1,-1);
        // A trained entry must not change the already offered prediction.
        tick();
        branch_pc=A+24; actual_pc=B; taken=1; train=1; tick(); train=0;
        if (predicted_pc !== A+28) $fatal(1,"changed stalled prediction");
        fetch(A+24,1,-1);
        if (predicted_pc !== B) $fatal(1,"BTB miss after taken training");
        train=1; taken=0; tick(); train=0;
        fetch(A+24,1,-1);
        if (predicted_pc !== A+28) $fatal(1,"direction counter failed to decay");
        // Redirect during a stalled request. A second redirect while waiting
        // for its response must supersede the first destination.
        redirect_to(A+32); tick();
        redirect_to(C);
        if (!i_valid || i_addr !== A+32) $fatal(1,"dropped unaccepted request");
        i_ready=1; tick(); i_ready=0;
        redirect_to(A+24);
        if (i_valid || valid) $fatal(1,"allocated during drain");
        i_rsp_valid=1; i_rsp_error=1; tick(); i_rsp_valid=0; i_rsp_error=0;
        if (!cache_hit) $fatal(1,"miss after redirect");
        tick();
        if (!valid || fetch_error || pc !== A+24) $fatal(1,"stale refill escaped");
        $display("PASS fetch groups replacement faults predictor redirect drain");
        $finish;
    end
endmodule

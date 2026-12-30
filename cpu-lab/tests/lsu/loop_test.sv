// A short branch/store loop crossing multiple ROB wraps. Model one fetch
// response on acceptance and one outstanding data write with delayed ack.
module loop_test;
    bit clk, rst, i_ready, i_rsp_valid, i_rsp_error, d_ready, d_rsp_valid, d_rsp_error;
    reg [31:0] i_rsp_data, d_rsp_data;
    wire i_valid, d_valid, d_write, retire_valid, halted;
    wire [31:0] i_addr, d_addr, d_wdata, retire_pc, retire_insn, retire_data, retire_next;
    wire [3:0] d_mask, retire_fault;
    wire [4:0] retire_rd;
    Parallax dut(.*);
    reg [31:0] words [0:7];
    reg [31:0] pc, pointer, expected, held;
    bit stall;
    integer cycle, delay, n, stores, commits, last_retire, grants, retired_stores, latency;

    initial begin
        if (!$value$plusargs("n=%d",n) || !$value$plusargs("latency=%d",latency))
            $fatal(1,"missing n or latency");
        words[0]=32'h1500fe0c;
        words[1]=32'h0280018d+(n<<12);
        words[2]=32'h5800118d;
        words[3]=32'h29800180;
        words[4]=32'h0280118c;
        words[5]=32'h53fff7ff;
        words[6]=32'h29800180;
        words[7]=32'h53ffffff;

        rst=1; i_ready=0; d_ready=0; d_rsp_data=0;
        #4 clk=1; #5 clk=0; #1 rst=0;
        delay=0; commits=0; stores=0; grants=0; retired_stores=0;
        pc=32'h80000000; pointer=32'h807f0000; last_retire=0;
        for (cycle=0;cycle<1400;cycle=cycle+1) begin
            i_ready=cycle%9!=0;
            d_ready=delay==0 && cycle%7>1;
            #1;
            i_rsp_data=words[i_addr[4:2]];
            i_rsp_valid=i_valid && i_ready;
            d_rsp_valid=delay==1;
            #1;
            if (stall && (!d_valid || d_addr!==held)) $fatal(1,"stalled write changed");
            stall=d_valid && !d_ready;
            held=d_addr;
            if (delay>0) delay=delay-1;
            if (d_valid) begin
                expected=32'h807f0000+4*(stores<n ? stores : n);
                if ({d_write,d_addr,d_mask,d_wdata}!=={1'b1,expected,4'hf,32'd0})
                    $fatal(1,"bad command %0d %h expected %h",cycle,d_addr,expected);
                if (d_ready) begin
                    if (stores>=grants) $fatal(1,"premature store at %0d",cycle);
                    delay=latency;
                    stores=stores+1;
                end
            end
            if (dut.grant) grants=grants+1;
            if (retire_valid) begin
                if (retire_fault!==0 || retire_pc!==pc || retire_insn!==words[pc[4:2]])
                    $fatal(1,"retire %0d observed %h expected %h",cycle,retire_pc,pc);
                case (pc[4:2])
                    2: pc=pc+(pointer==32'h807f0000+4*n ? 16 : 4);
                    3,6: begin retired_stores=retired_stores+1; pc=pc+4; end
                    4: begin pointer=pointer+4; pc=pc+4; end
                    5: pc=pc-12;
                    7: pc=pc-4;
                    default: pc=pc+4;
                endcase
                if (retire_next!==pc) $fatal(1,"wrong successor at %0d",cycle);
                commits=commits+1;
                last_retire=cycle;
            end
            #3 clk=1; #5 clk=0;
        end
        if (grants<retired_stores || grants>retired_stores+1)
            $fatal(1,"store tickets=%0d retirement=%0d",grants,retired_stores);
        if (last_retire<1300 || stores<n+5 || halted)
            $fatal(1,"no progress %d %d",last_retire,stores);
        $display("PASS n=%0d delay=%0d commits=%0d last=%0d stores=%0d grants=%0d retired_stores=%0d",
                 n,latency,commits,last_retire,stores,grants,retired_stores);
        $finish;
    end
endmodule

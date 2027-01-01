module test_atomic;
    reg clk = 0, rst = 1;
    wire mem_valid, mem_store, retire, trap;
    wire [63:0] mem_addr, mem_wdata, pc, data, reason;
    wire [1:0] mem_size;
    wire [4:0] rd;
    reg [63:0] mem [0:127];
    reg [63:0] cycles = 0;
    wire mem_ready = cycles[1:0] == 2;
    wire [63:0] mem_rdata = mem[mem_addr[9:3]];
    integer step = 0, stores = 0;
    SystemCore dut(.clk(clk), .rst(rst), .boot(64'h80000000), .ticks(cycles), .irq(12'b0),
        .mem_valid(mem_valid), .mem_store(mem_store), .mem_addr(mem_addr),
        .mem_size(mem_size), .mem_wdata(mem_wdata), .mem_ready(mem_ready),
        .mem_rdata(mem_rdata), .mem_error(1'b0), .mem_retry(1'b0),
        .retire(retire), .pc(pc), .rd(rd), .data(data), .trap(trap), .reason(reason));

    initial begin
        $readmemh("test_atomic.hex", mem);
        repeat (2) begin #5 clk = 1; #5 clk = 0; end
        rst = 0;
        repeat (1000) begin
            #5;
            if (trap) $fatal(1,"pc=%h trap=%h",pc,reason);
            if (mem_valid && mem_ready) begin
                if (mem_size !== 3 || mem_addr[63:10] !== (64'h80000000 >> 10) || mem_addr[2:0] !== 0)
                    $fatal(1,"bad physical request addr=%h size=%h",mem_addr,mem_size);
                if (mem_store) begin
                    if (mem_wdata !== 64'hbf80000000000000) $fatal(1,"writeback %h",mem_wdata);
                    mem[mem_addr[9:3]] <= mem_wdata;
                    stores = stores+1;
                end
            end
            if (retire && rd == 10) begin
                case (step)
                    0: if (data !== 64'h3ff0000000000000) $fatal(1,"LR.D %h", data);
                    1: if (data !== 1) $fatal(1,"SC.D %h", data);
                    2: if (data !== 64'h4000000000000000) $fatal(1,"AMOXOR.D %h", data);
                    3: if (data !== -64'd2) $fatal(1,"FLD after AMO %h", data);
                    4: if (data !== 64'h3f800000) $fatal(1,"AMOXOR.W %h", data);
                    5: if (data !== -64'd1) $fatal(1,"FLW after AMO %h", data);
                    6: begin
                        if (data !== 777 || stores != 1) $fatal(1,"missing writeback");
                        $display("PASS cached SystemCore RV64IMAFD LR/SC, AMO, fence.i in %d cycles",cycles);
                        $finish;
                    end
                endcase
                step = step+1;
            end
            clk = 1;
            #5 clk = 0;
            cycles = cycles+1;
        end
        $fatal(1,"timeout pc=%h",pc);
    end
endmodule

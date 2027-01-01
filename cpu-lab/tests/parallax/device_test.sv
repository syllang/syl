// Exercise the actual issue / queue / irrevocable head path. The responder
// is a deterministic byte source. Board routing is tested separately.
module device_test;
    bit clk, rst;
    bit i_ready=1, i_rsp_valid, i_rsp_error, d_ready, d_rsp_valid, d_rsp_error;
    reg [31:0] i_rsp_data, d_rsp_data=32'h76543210;
    wire i_valid, d_valid, d_write, retire_valid, halted;
    wire [31:0] i_addr, d_addr, d_wdata, retire_pc, retire_insn, retire_data, retire_next;
    wire [3:0] d_mask, retire_fault;
    wire [4:0] retire_rd;
    Parallax dut(.*);
    localparam [31:0] BASE=32'h80000000;
    reg [31:0] rom [0:31];
    reg [31:0] address [0:6];
    reg [6:0] classified, authorized, seen;
    integer i, k, cycle, port, count, holdoff;
    bit wrong_seen, store, pending, trap;
    task tick;
        begin #4; clk=1; #4; clk=0; #2; end
    endtask
    initial begin
        address[0]=32'hbfcfffff;
        address[1]=32'hbfd00000;
        address[2]=32'hbfd003ff;
        address[3]=32'hbfd00400;
        address[4]=32'hc00fffff;
        address[5]=32'hc0100000;
        address[6]=32'hc0100001;
        for (i=0;i<32;i=i+1) rom[i]=0;
        for (i=0;i<7;i=i+1) begin
            // lu12i.w r3,hi(addr+2048) / ld.bu r4,r3,lo(addr)
            rom[2*i]=32'h14000003 | (((address[i]+2048)>>12)<<5);
            rom[2*i+1]=32'h2a000064 | (address[i][11:0]<<10);
        end
        rom[14]=32'h14000003 | (32'hbfd00<<5);
        rom[15]=32'h15000005; // lu12i.w r5,0x80000
        rom[16]=32'h288000a6; // delayed RAM load to r6
        rom[17]=32'h50001000; // b +16
        store=$test$plusargs("store");
        rom[18]=store ? 32'h29000064 : 32'h2a100064; // st.b at UART or ld.bu just beyond UART
        rom[21]=32'h4c000060; // jirl r0,r3,0 must fault on instruction fetch
        classified=0; authorized=0; seen=0; port=0; count=0;
        rst=1; tick(); tick(); rst=0;
        for (cycle=0;cycle<3000;cycle=cycle+1) begin
            i_rsp_valid=i_valid; i_rsp_data=i_addr[11:7]==0 ? rom[i_addr[6:2]] : 0;
            d_ready=!pending && (cycle%3==0);
            d_rsp_valid=pending && holdoff==0;
            #2;
            if (i_valid && i_addr[31:12] !== BASE[31:12]) $fatal(1,"device fetch %h",i_addr);
            if (dut.issue && dut.to_mem) begin
                k=(dut.xpc-BASE)>>2;
                if (k<14) begin
                    i=k/2;
                    if (dut.x_addr !== address[i] || dut.device !== (i>=1 && i<=5))
                        $fatal(1,"classification %h %b",dut.x_addr,dut.device);
                    classified[i]=1;
                    $display("AGU %h device=%b",dut.x_addr,dut.device);
                end
                if (k==18 && dut.device && dut.xword[24]==store) wrong_seen=1;
            end
            if (dut.grant) begin
                k=(dut.pcs[dut.head]-BASE)>>2;
                if (k<3 || k>11 || !(k%2) || authorized[k/2]) $fatal(1,"bad grant %d",k);
                authorized[k/2]=1;
            end
            if (d_valid) begin
                if (d_write || port>7 || pending) $fatal(1,"unexpected data request");
                if (port<7) begin
                    if (d_addr !== (address[port]&~3) || d_mask !== (1<<address[port][1:0]))
                        $fatal(1,"data address/mask %h %x",d_addr,d_mask);
                    if (port>=1 && port<=5 && (!authorized[port] ||
                        dut.pcs[dut.head] !== BASE+8*port+4)) $fatal(1,"speculative device read");
                end else if (d_addr !== BASE) $fatal(1,"RAM probe");
            end
            if (retire_valid) begin
                if (retire_pc==32'hbfd00000) begin
                    if (retire_fault !== 4 || retire_rd !== 0) $fatal(1,"device execution");
                    trap=1;
                end else begin
                    if (retire_fault !== 0 || retire_pc !== BASE+4*(count<18 ? count : 21))
                        $fatal(1,"retirement %h",retire_pc);
                    if (count<14 && count%2) begin
                        i=count/2;
                        if (retire_data !== ((d_rsp_data>>(8*address[i][1:0]))&255))
                            $fatal(1,"load data %h",retire_data);
                        seen[i]=1;
                    end
                    count=count+1;
                end
            end
            if (halted) begin
                $display("trap %d count %d port %d classified %h seen %h grant %h wrong %b store %b",trap,count,port,classified,seen,authorized,wrong_seen,store);
                if (!trap || count!=19 || port!=8 || classified!=127 || seen!=127 ||
                    authorized!=62 || !wrong_seen) $fatal(1,"missing coverage");
                $display("PASS device bounds, ROB grants, wrong-path access, non-executable MMIO");
                $finish;
            end
            if (d_valid && d_ready) begin
                holdoff=port==7 ? 128 : 5;
                pending=1;
                port=port+1;
            end
            tick();
            if (d_rsp_valid) pending=0;
            if (pending) holdoff=holdoff-1;
        end
        $fatal(1,"timeout");
    end
endmodule

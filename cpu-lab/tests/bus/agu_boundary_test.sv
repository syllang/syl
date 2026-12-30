module agu_boundary_test;
    reg [31:0] pc=0, insn, a, b=0;
    wire [31:0] value, next_pc, address;
    wire taken, device;
    wire [3:0] fault;
    LaExecute dut(.*);
    integer fd, count=0;
    reg [31:0] expected_addr;
    reg expected_device;
    reg [3:0] expected_fault;
    initial begin
        fd=$fopen("agu_vectors.txt","r");
        if(!fd) $fatal(1,"missing address vectors");
        while($fscanf(fd,"%h %h %h %h %h",a,insn,expected_addr,expected_device,expected_fault)==5) begin
            #1;
            if(address!==expected_addr || device!==expected_device || fault!==expected_fault)
                $fatal(1,"AGU a=%h insn=%h got=%h,%b,%d expected=%h,%b,%d",
                    a,insn,address,device,fault,expected_addr,expected_device,expected_fault);
            if(address=='hbfcfffff || address=='hbfd00000 || address=='hbfd003ff ||
               address=='hbfd00400 || address=='hc00fffff || address=='hc0100000 || address=='hc0100001)
                $display("AGU addr=%h device=%b fault=%d insn=%h",address,device,fault,insn);
            count++;
        end
        $display("PASS AGU count=%0d",count);
        $finish;
    end
endmodule

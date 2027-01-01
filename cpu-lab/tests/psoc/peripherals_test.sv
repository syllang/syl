`timescale 1ns/1ps
module peripherals_test;
    reg clk = 0, rst = 1, rx = 1;
    always #5 clk = ~clk;
    reg i_valid = 0, d_valid = 0, d_write = 0;
    reg [31:0] i_addr, d_addr, d_wdata;
    reg [3:0] d_mask;
    wire i_ready, d_ready, i_rsp_valid, d_rsp_valid, i_rsp_error, d_rsp_error;
    wire [31:0] i_rsp_data, d_rsp_data, ram_out;
    wire base_en, ext_en, ram_drive, ram_we, tx, serial_error;
    wire [3:0] ram_mask;
    wire [19:0] ram_addr;
    reg [31:0] base_in = 32'hcafef00d, ext_in = 32'hdeadbeef;
    Peripherals dut(.*);
    integer pulses = 0;
    always @(posedge ram_we) begin
        if (!ram_drive || !ext_en || base_en || ram_addr !== 20'hfffff ||
            ram_mask !== 4'b0101 || ram_out !== 32'h12345678) $fatal(1,"write pins");
        pulses = pulses + 1;
    end
    task access(input [31:0] addr, input [3:0] mask, input [31:0] data,
                input [31:0] expected, input fault);
        begin
            d_addr = addr; d_valid = 1; d_write = |mask; d_mask = mask; d_wdata = data;
            @(posedge clk);
            while (!d_ready) @(posedge clk);
            @(negedge clk); d_valid = 0; d_addr = 0; d_mask = 0; d_wdata = 0;
            while (!d_rsp_valid) @(negedge clk);
            if (d_rsp_data !== expected || d_rsp_error !== fault)
                $fatal(1, "addr=%h data=%h expected=%h error=%b",addr,d_rsp_data,expected,d_rsp_error);
            @(negedge clk);
        end
    endtask
    task send(input [7:0] data, input stop);
        integer j;
        begin
            rx = 0; repeat(16) @(negedge clk);
            for (j=0;j<8;j=j+1) begin rx=data[j]; repeat(16) @(negedge clk); end
            rx = stop; repeat(16) @(negedge clk); rx = 1;
        end
    endtask
    integer j;
    localparam [9:0] FRAME = {1'b1,8'ha3,1'b0};
    initial begin
        repeat(3) @(negedge clk); rst = 0;
        // First tie goes to data, next tie goes to instruction fetch.
        i_addr = 'h80000000; i_valid = 1;
        access('h80400000,0,0,ext_in,0);
        d_valid = 1; d_addr = 'h80400000;
        @(posedge clk); if (!i_ready || d_ready) $fatal(1, "arbitration");
        @(negedge clk); i_valid = 0; d_valid = 0;
        while (!i_rsp_valid) @(negedge clk);
        if (i_rsp_error || i_rsp_data !== base_in || ram_addr !== 0) $fatal(1, "base read");
        @(negedge clk);
        access('h807ffffc,5,'h12345678,0,0);
        access('h803ffffc,0,0,base_in,0);
        access('h80800000,0,0,0,1);
        access('hbfd00400,0,0,0,1);
        access('hbfd003fc,1,0,0,1);
        access('hbfd003f8,2,0,0,1);
        if (pulses != 1) $fatal(1,"write duplication");
        access('hbfd003fc,0,0,1,0);
        access('hbfd003f8,1,'ha3,0,0);
        for (j=0;j<10;j=j+1) begin
            repeat(16) begin
                if (tx !== FRAME[j]) $fatal(1,"tx bit %d",j);
                @(negedge clk);
            end
        end
        send(8'h88,1); send(8'h5b,1);
        access('hbfd00004,0,0,'h203,0);
        access('hbfd003f8,0,0,'h88,0);
        access('hbfd003fc,0,0,'h103,0);
        access('hbfd00000,0,0,'h5b,0);
        access('hbfd003fc,0,0,1,0);
        if (serial_error || !tx) $fatal(1,"serial failure");
        send(8'h44,0);
        if (!serial_error) $fatal(1,"missing framing error");
        d_valid = 1; d_addr = 'h80000000;
        @(negedge clk); rst = 1; d_valid = 0;
        @(negedge clk);
        if (serial_error || ram_we || base_en || ext_en || d_rsp_valid) $fatal(1,"reset");
        rst = 0; repeat(9) @(negedge clk);
        access('hbfd003fc,0,0,1,0);
        $display("PASS peripherals"); $finish;
    end
    initial #30000 $fatal(1,"timeout");
endmodule

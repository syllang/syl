// ThinPAD pin subset. The CPLD must release the shared BaseRAM byte lane.
module thinpad_top(
    input wire clk_50M, reset_btn, rxd,
    output wire txd, uart_rdn, uart_wrn,
    inout wire [31:0] base_ram_data, ext_ram_data,
    output wire [19:0] base_ram_addr, ext_ram_addr,
    output wire [3:0] base_ram_be_n, ext_ram_be_n,
    output wire base_ram_ce_n, base_ram_oe_n, base_ram_we_n,
    output wire ext_ram_ce_n, ext_ram_oe_n, ext_ram_we_n
);
    assign uart_rdn = 1;
    assign uart_wrn = 1;
    wire clk_cpu, locked;
    clk_wiz_0 pll(.clk_in1(clk_50M), .reset(reset_btn),
        .clk_out1(clk_cpu), .locked(locked));
    (* ASYNC_REG = "TRUE" *) reg [2:0] reset_pipe = 3'b111;
    (* ASYNC_REG = "TRUE" *) reg [1:0] rx_pipe = 2'b11;
    always @(posedge clk_cpu or negedge locked)
        if (!locked) reset_pipe <= 3'b111;
        else reset_pipe <= {reset_pipe[1:0],1'b0};
    always @(posedge clk_cpu)
        rx_pipe <= {rx_pipe[0],rxd};

    wire clk = clk_cpu, rst = reset_pipe[2], rx = rx_pipe[1];
    wire i_valid, i_ready, i_rsp_valid, i_rsp_error;
    wire d_valid, d_ready, d_rsp_valid, d_rsp_error, d_write;
    wire [31:0] i_addr, i_rsp_data, d_addr, d_rsp_data, d_wdata;
    wire [3:0] d_mask;
    wire retire_valid, halted;
    wire [31:0] retire_pc, retire_insn, retire_data, retire_next;
    wire [4:0] retire_rd;
    wire [3:0] retire_fault;
    Parallax core(.*);

    wire base_en, ext_en, ram_we, ram_drive, serial_error;
    wire [19:0] ram_addr;
    wire [31:0] ram_out;
    wire [3:0] ram_mask;
    Peripherals bus(.base_in(base_ram_data), .ext_in(ext_ram_data), .tx(txd), .*);

    assign base_ram_addr = ram_addr;
    assign ext_ram_addr = ram_addr;
    assign base_ram_be_n = ~ram_mask;
    assign ext_ram_be_n = ~ram_mask;
    assign base_ram_ce_n = !base_en;
    assign ext_ram_ce_n = !ext_en;
    assign base_ram_oe_n = !base_en || ram_drive;
    assign ext_ram_oe_n = !ext_en || ram_drive;
    assign base_ram_we_n = !(base_en && ram_we);
    assign ext_ram_we_n = !(ext_en && ram_we);
    assign base_ram_data = base_en && ram_drive ? ram_out : 32'bz;
    assign ext_ram_data = ext_en && ram_drive ? ram_out : 32'bz;
endmodule

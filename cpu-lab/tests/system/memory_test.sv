// Simulation peers for the actual System RAM port. The first rising edge
// captures a synchronous read. Writes are atomic on accepted, good commands.
module LocalRamTest (
    input clk, rst, ram_valid, ram_write, ram_err, ram_bank,
    input [19:0] ram_word, input [3:0] ram_mask, input [31:0] ram_wdata,
    output ram_ready, output [31:0] ram_rdata
);
    reg [31:0] words [0:2097151];
    reg valid;
    reg [31:0] read_word;
    wire [20:0] addr = {ram_bank, ram_word};
    initial $readmemh("image.hex", words);
    assign ram_ready = valid;
    assign ram_rdata = read_word;
    integer lane;
    always @(posedge clk) begin
        valid <= !rst && ram_valid && !valid;
        if (ram_valid && !valid) read_word <= words[addr];
        if (!rst && ram_valid && valid && ram_write && !ram_err)
            for (lane = 0; lane < 4; lane = lane + 1)
                if (ram_mask[lane])
                    words[addr][lane*8 +: 8] <= ram_wdata[lane*8 +: 8];
    end
endmodule

// One asynchronous SRAM chip. Drive only enabled bytes on reads and
// capture write data at the end of the active-low write pulse.
module SramChipTest (
    input ce_n, oe_n, we_n, input [3:0] be_n,
    input [19:0] address, inout [31:0] dq
);
    reg [31:0] words [0:1048575];
    genvar lane;
    generate for (lane = 0; lane < 4; lane = lane + 1) begin : bytes
        assign dq[8*lane +: 8] = (!ce_n && !oe_n && we_n && !be_n[lane])
            ? words[address][8*lane +: 8] : 8'bz;
        always @(posedge we_n)
            if (!ce_n && !be_n[lane]) words[address][8*lane +: 8] <= dq[8*lane +: 8];
    end endgenerate
endmodule

module ExternalRamTest (
    input clk, rst, ram_valid, ram_write, ram_err, ram_bank,
    input [19:0] ram_word, input [3:0] ram_mask, input [31:0] ram_wdata,
    output ram_ready, output [31:0] ram_rdata
);
    reg [2:0] age;
    assign ram_ready = age == 3;
    always @(posedge clk)
        if (rst || !ram_valid || ram_ready) age <= 0;
        else age <= age + 1;
    wire [31:0] dq;
    wire [3:0] be_n = ~ram_mask;
    wire we_n = !(ram_valid && ram_ready && ram_write && !ram_err && !clk);
    wire oe_n = ram_write || !ram_valid;
    assign dq = ram_valid && ram_write ? ram_wdata : 32'bz;
    assign ram_rdata = dq;
    SramChipTest lo(!ram_valid || ram_bank, oe_n, we_n, be_n, ram_word, dq);
    SramChipTest hi(!ram_valid || !ram_bank, oe_n, we_n, be_n, ram_word, dq);
    initial begin
        $readmemh("lo.hex", lo.words);
        $readmemh("hi.hex", hi.words);
    end
endmodule

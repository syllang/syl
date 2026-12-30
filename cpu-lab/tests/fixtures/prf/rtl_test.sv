`timescale 1ns/1ps
module RtlTest;
  reg clk = 0;
  reg rst;
  reg [4:0] wen;
  reg [29:0] waddr;
  reg [159:0] wdata;
  reg [47:0] raddr;
  wire [255:0] rdata;
  reg [255:0] prior, updated;
  reg [755:0] vectors [0:255];
  integer i;
  Prf dut(.*);
  wire [255:0] original;
  RefPrf ref_dut(.rdata(original), .*);
  initial begin
    $readmemb("vectors_test.bin", vectors);
    for (i=0; i<256; i=i+1) begin
      {rst, wen, waddr, wdata, raddr, prior, updated} = vectors[i];
      #1;
      if (i != 0 && (rdata !== prior || original !== prior)) $fatal(1, "before edge %0d", i);
      clk = 1;
      #1;
      if (rdata !== updated || original !== updated) $fatal(1, "after edge %0d", i);
      clk = 0;
      #1;
    end
    $display("PASS 256 cycles");
    $finish;
  end
endmodule

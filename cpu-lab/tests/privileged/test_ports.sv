// Drive a complete pre-edge transaction and report observable state.
module test_ports;
  localparam X = `XLEN;
  logic clk = 0;
  logic rst, sys, exception, boundary, fp_dirty;
  logic [X-1:0] pc, src1, src2, tval, hart;
  logic [31:0] insn;
  logic [5:0] cause;
  logic [1:0] retired, check_mode;
  logic [11:0] irq;
  logic [63:0] ticks;
  logic [4:0] fp_flags;
  wire sys_ok, redirect, trap, interrupt, fence, ext_event;
  wire [X-1:0] sys_data, target, reason, badaddr, status, satp, fence_va, fence_asid;
  wire [1:0] mode, dmode;
  wire [127:0] pmpcfg;
  wire [863:0] pmpaddr;
  wire [2:0] frm;
  logic [55:0] addr;
  logic [2:0] size, access;
  wire allow;
  Priv priv (.*);
  Pmp pmp (.mode(check_mode), .*);
  integer fd, n;
  initial begin
    fd = $fopen("test_vectors.txt", "r");
    if (!fd) $fatal(1, "open");
    while (!$feof(fd)) begin
      n = $fscanf(fd, "%h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h\n",
        rst, pc, insn, src1, src2, sys, exception, cause, tval, retired, boundary, irq,
        ticks, hart, fp_flags, fp_dirty, check_mode, addr, size, access);
      if (n != 20) $fatal(1, "bad stimulus");
      #1;
      if (!rst) $display("%h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h",
        sys_ok, sys_data, redirect, target, trap, interrupt, reason, badaddr, mode, dmode,
        status, satp, fence, fence_va, fence_asid, pmpcfg, pmpaddr, frm, ext_event, allow);
      clk = 1;
      #1 clk = 0;
    end
  end
endmodule

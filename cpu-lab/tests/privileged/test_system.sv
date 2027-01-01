// Non-speculative physical RAM and shutdown device. Inject stalls and retries
// on both loads and stores. Sample retirement immediately before the edge.
module test_system;
  logic clk = 0;
  logic rst = 1;
  logic [63:0] boot = 'h80000000;
  logic [63:0] ticks = 0;
  logic [11:0] irq = 0;
  wire mem_valid, mem_store;
  wire [63:0] mem_addr, mem_wdata;
  wire [1:0] mem_size;
  logic mem_ready, mem_retry;
  logic [63:0] mem_rdata;
  logic mem_error = 0;
  wire retire, trap, irq_taken;
  wire [1:0] mode;
  wire [4:0] rd;
  wire [31:0] insn;
  wire [63:0] pc, data, reason, badaddr, status, satp, target;
`ifdef POLICY
  wire accepted, event_valid, flushed, policy_fault;
  wire [63:0] event_data;
  InstalledCore dut (.*);
`else
  SystemCore dut (.*);
`endif
  logic [7:0] ram [0:65535];
  integer i, n;
  logic finished = 0;
  initial begin
    $readmemh("test_image.hex", ram);
    for (ticks = 0; ticks < 5000; ticks++) begin
      rst = ticks < 2;
      mem_ready = ticks % 5 != 1;
      mem_retry = ticks % 11 == 3;
      mem_rdata = 0;
      #1;
      if (mem_valid) begin
        if (mem_addr >= boot && mem_addr < boot+65536) begin
          for (i = 0; i < (1 << mem_size); i++)
            mem_rdata[i*8 +: 8] = ram[mem_addr[15:0]+i];
        end else if (mem_addr != 'h100000 || !mem_store)
          $fatal(1, "unexpected physical address %h", mem_addr);
      end
      #1;
`ifdef POLICY
      if (accepted || event_valid || flushed || policy_fault)
        $display("policy %h %h %h %h %h %h %h", pc, insn, accepted,
          event_valid, event_valid ? event_data : 0, flushed, policy_fault);
      if ((accepted && !retire) || ((event_valid || flushed) && !accepted))
        $fatal(1, "uncommitted policy action");
`endif
      if (trap && retire) $fatal(1, "trap retired");
      if (retire || trap)
        $display("event %h %h %h %h %h %h %h %h %h %h %h", pc, mode, status, insn,
          rd, rd != 0 ? data : 0, trap, irq_taken, trap ? reason : 0,
          trap ? badaddr : 0, trap ? target : 0);
      if (mem_valid && mem_ready && !mem_retry && mem_store) begin
        if (mem_addr == 'h100000) begin
          if (mem_size != 2 || mem_wdata != 'h5555) $fatal(1, "bad shutdown");
          finished = 1;
        end else begin
          for (i = 0; i < (1 << mem_size); i++)
            ram[mem_addr[15:0]+i] = mem_wdata[i*8 +: 8];
        end
      end
      clk = 1;
      #1 clk = 0;
      if (finished) $finish;
    end
    $fatal(1, "timeout");
  end
endmodule

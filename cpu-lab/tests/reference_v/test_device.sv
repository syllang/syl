`timescale 1ns/1ps
module test_device;
  reg [31:0] rom[0:1023], ram[0:1023];
  reg clk = 0, reset = 1;
  always #5 clk = !clk;
  initial begin
    $dumpfile("reference.vcd");
    $dumpvars(1, test_device);
    for (integer i = 0; i < 1024; i++) rom[i] = 32'h00000013;
    $readmemh("image.hex", rom, 0, `WORDS-1);
    repeat(8) @(negedge clk);
    reset = 0;
  end
  integer cycles = 0, concurrent = 0, stalled = 0;
  integer count = 0, add4 = 0;
  wire fetch, fid, request, did, write;
  wire [31:0] pc, addr, data;
  wire [3:0] mask;
  reg fetch_rsp = 0, data_rsp = 0, fetch_id, data_id;
  reg [31:0] rdata;
`ifdef DUAL
  reg [63:0] instruction;
`else
  reg [31:0] instruction;
`endif
`ifdef CFU
  wire cmd, rsp_ready;
  wire [31:0] x, y, raw;
  wire [2:0] state_id, function_id;
  wire [3:0] cfu_id;
  reg [31:0] result;
  reg [15:0] random_bits = `SEED;
  reg [3:0] delay_left = 0;
  reg held = 0, rsp = 0;
  reg [105:0] old_payload;
  wire ready = random_bits[0] && delay_left == 0 && !rsp;
  wire [105:0] payload = {cfu_id, state_id, function_id, raw, x, y};
`endif

  VexiiRiscv dut (
    .clk(clk), .reset(reset),
    .PrivilegedPlugin_logic_rdtime(64'b0),
    .PrivilegedPlugin_logic_harts_0_int_m_timer(1'b0),
    .PrivilegedPlugin_logic_harts_0_int_m_external(1'b0),
    .PrivilegedPlugin_logic_harts_0_int_m_software(1'b0),
    .FetchCachelessPlugin_logic_bus_cmd_valid(fetch),
    .FetchCachelessPlugin_logic_bus_cmd_ready(1'b1),
    .FetchCachelessPlugin_logic_bus_cmd_payload_address(pc),
    .FetchCachelessPlugin_logic_bus_cmd_payload_id(fid),
    .FetchCachelessPlugin_logic_bus_rsp_valid(fetch_rsp),
    .FetchCachelessPlugin_logic_bus_rsp_payload_id(fetch_id),
    .FetchCachelessPlugin_logic_bus_rsp_payload_word(instruction),
    .FetchCachelessPlugin_logic_bus_rsp_payload_error(1'b0),
`ifdef CFU
    .CfuPlugin_logic_bus_cmd_valid(cmd),
    .CfuPlugin_logic_bus_cmd_ready(ready),
    .CfuPlugin_logic_bus_cmd_payload_inputs_0(x),
    .CfuPlugin_logic_bus_cmd_payload_inputs_1(y),
    .CfuPlugin_logic_bus_cmd_payload_cfu_index(cfu_id),
    .CfuPlugin_logic_bus_cmd_payload_state_index(state_id),
    .CfuPlugin_logic_bus_cmd_payload_function_id(function_id),
    .CfuPlugin_logic_bus_cmd_payload_raw_insn(raw),
    .CfuPlugin_logic_bus_rsp_valid(rsp),
    .CfuPlugin_logic_bus_rsp_ready(rsp_ready),
    .CfuPlugin_logic_bus_rsp_payload_outputs_0(result),
    .CfuPlugin_logic_bus_rsp_payload_status(3'b0),
`endif
    .LsuCachelessPlugin_logic_bus_cmd_valid(request),
    .LsuCachelessPlugin_logic_bus_cmd_ready(1'b1),
    .LsuCachelessPlugin_logic_bus_cmd_payload_write(write),
    .LsuCachelessPlugin_logic_bus_cmd_payload_mask(mask),
    .LsuCachelessPlugin_logic_bus_cmd_payload_address(addr),
    .LsuCachelessPlugin_logic_bus_cmd_payload_data(data),
    .LsuCachelessPlugin_logic_bus_cmd_payload_id(did),
    .LsuCachelessPlugin_logic_bus_rsp_valid(data_rsp),
    .LsuCachelessPlugin_logic_bus_rsp_payload_id(data_id),
    .LsuCachelessPlugin_logic_bus_rsp_payload_data(rdata),
    .LsuCachelessPlugin_logic_bus_rsp_payload_error(1'b0)
  );
  wire wb0 = dut.lane0_integer_WriteBackPlugin_logic_write_port_valid;
`ifdef DUAL
  wire wb1 = dut.lane1_integer_WriteBackPlugin_logic_write_port_valid;
`endif
  // Whiteboxer commit ports are age ordered even when slot zero uses lane one.
  task retire(input [31:0] retired_pc, input [31:0] insn, input lane_zero);

    begin
      $display("RET %08x %08x", retired_pc, insn);
      if (lane_zero && wb0) $display("WB %02x %08x",
        dut.lane0_integer_WriteBackPlugin_logic_write_port_address,
        dut.lane0_integer_WriteBackPlugin_logic_write_port_data);
`ifdef DUAL
      if (!lane_zero && wb1) $display("WB %02x %08x",
        dut.lane1_integer_WriteBackPlugin_logic_write_port_address,
        dut.lane1_integer_WriteBackPlugin_logic_write_port_data);
`endif
      if (retired_pc == 32'h80000000 + 4*(`WORDS-2)) begin
        $display("END %0d %0d %0d %0d %0d", cycles, concurrent, add4, count, stalled);
        $finish;
      end
    end
  endtask
  always @(posedge clk) if (!reset) begin
    if (dut.WhiteboxerPlugin_logic_commits_ports_0_valid)
      retire(dut.WhiteboxerPlugin_logic_commits_ports_0_pc,
             dut.WhiteboxerPlugin_logic_commits_ports_0_uop,
             dut.WhiteboxerPlugin_logic_commits_ports_0_oh_0);
`ifdef DUAL
    if (dut.WhiteboxerPlugin_logic_commits_ports_1_valid)
      retire(dut.WhiteboxerPlugin_logic_commits_ports_1_pc,
             dut.WhiteboxerPlugin_logic_commits_ports_1_uop,
             dut.WhiteboxerPlugin_logic_commits_ports_1_oh_0);
`endif
    cycles <= cycles + 1;
    if (cycles > 20000) $fatal(1, "timeout");
`ifdef DUAL
    if (wb0 && wb1) concurrent <= concurrent + 1;
`endif
`ifdef ADD4_0
    if (dut.early0_SimdAddPlugin_logic_wb_valid &&
        dut.lane0_integer_WriteBackPlugin_logic_stages_0_write_valid) add4 <= add4 + 1;
`endif
`ifdef ADD4_1
    if (dut.early1_SimdAddPlugin_logic_wb_valid &&
        dut.lane1_integer_WriteBackPlugin_logic_stages_0_write_valid) add4 <= add4 + 1;
`endif
    fetch_rsp <= fetch;
    fetch_id <= fid;
    if (fetch && pc[31:12] !== 20'h80000) $fatal(1,"bad PC %x", pc);
`ifdef DUAL
    instruction <= {rom[{pc[11:3],1'b1}], rom[{pc[11:3],1'b0}]};
`else
    instruction <= rom[pc[11:2]];
`endif
    data_rsp <= request;
    data_id <= did;
    if (request) begin
      if (addr[31:12] !== 20'h80001 || addr[1:0] !== 0 || mask !== 4'hf)
        $fatal(1,"bad LSU %x", addr);
      rdata <= ram[addr[11:2]];
      if (write) begin
        ram[addr[11:2]] <= data;
        $display("SW %08x %08x", addr, data);
      end
    end
`ifdef CFU
    random_bits <= {random_bits[14:0], ^(random_bits & 16'hb400)};
    if (cmd !== 1'b1 && cmd !== 1'b0) $fatal(1, "unknown CFU valid");
    if (held && (cmd !== 1 || old_payload !== payload)) $fatal(1,"unstable CFU");
    held <= cmd && !ready;
    old_payload <= payload;
    if (cmd && !ready) stalled <= stalled + 1;
    if (cmd && ready) begin
      if (function_id !== 0) $fatal(1, "bad function");
      $display("CFU %x %x %08x %08x %08x", cfu_id, state_id, raw, x, y);
      count <= count + 1;
      result <= (x ^ y) + count + 1;
      delay_left <= 1 + random_bits[3:1];
    end
    if (delay_left != 0) begin
      delay_left <= delay_left - 1;
      if (delay_left == 1) rsp <= 1;
    end
    if (rsp && rsp_ready) rsp <= 0;
`endif
  end
endmodule

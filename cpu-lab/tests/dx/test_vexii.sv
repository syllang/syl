// Vexii native cacheless request/response ports. Single issue, one-cycle RAM,
// deterministic backpressure. AMOs and out-of-window data are unexpected.
module test_vexii;
  parameter X = `XLEN;
  reg clk=0, reset=1;
  always #5 clk=!clk;
  reg [7:0] ram [0:65535];
  integer n, cycles=0;
  initial begin
    $readmemh("image.hex",ram);
    repeat (8) @(negedge clk);
    reset=0;
  end
  wire [31:0] ia, da;
  wire fetch, request, store, iid, did;
  wire [X-1:0] wd;
  wire [X/8-1:0] mask;
  reg [31:0] ir;
  reg [X-1:0] dr;
  reg irsp=0, drsp=0, irid, drid;
  wire iready=cycles%5!=1, dready=cycles%4!=2;
  wire [31:0] base=da & ~(X/8-1);
  VexiiRiscv dut(
    .clk(clk),.reset(reset),
    .PrivilegedPlugin_logic_rdtime(64'b0),
    .PrivilegedPlugin_logic_harts_0_int_m_timer(1'b0),
    .PrivilegedPlugin_logic_harts_0_int_m_external(1'b0),
    .PrivilegedPlugin_logic_harts_0_int_m_software(1'b0),
`ifdef SV39
    .PrivilegedPlugin_logic_harts_0_int_s_external(1'b0),
    .LsuCachelessPlugin_logic_bus_rsp_payload_scMiss(1'b0),
`endif
    .FetchCachelessPlugin_logic_bus_cmd_valid(fetch),
    .FetchCachelessPlugin_logic_bus_cmd_ready(iready),
    .FetchCachelessPlugin_logic_bus_cmd_payload_address(ia),
    .FetchCachelessPlugin_logic_bus_cmd_payload_id(iid),
    .FetchCachelessPlugin_logic_bus_rsp_valid(irsp),
    .FetchCachelessPlugin_logic_bus_rsp_payload_id(irid),
    .FetchCachelessPlugin_logic_bus_rsp_payload_word(ir),
    .FetchCachelessPlugin_logic_bus_rsp_payload_error(1'b0),
    .LsuCachelessPlugin_logic_bus_cmd_valid(request),
    .LsuCachelessPlugin_logic_bus_cmd_ready(dready),
    .LsuCachelessPlugin_logic_bus_cmd_payload_write(store),
    .LsuCachelessPlugin_logic_bus_cmd_payload_mask(mask),
    .LsuCachelessPlugin_logic_bus_cmd_payload_address(da),
    .LsuCachelessPlugin_logic_bus_cmd_payload_data(wd),
    .LsuCachelessPlugin_logic_bus_cmd_payload_id(did),
    .LsuCachelessPlugin_logic_bus_rsp_valid(drsp),
    .LsuCachelessPlugin_logic_bus_rsp_payload_id(drid),
    .LsuCachelessPlugin_logic_bus_rsp_payload_data(dr),
    .LsuCachelessPlugin_logic_bus_rsp_payload_error(1'b0)
  );
  wire wb=dut.lane0_integer_WriteBackPlugin_logic_write_port_valid;
  wire [4:0] rd=dut.lane0_integer_WriteBackPlugin_logic_write_port_address;
  wire [X-1:0] data=dut.lane0_integer_WriteBackPlugin_logic_write_port_data;
  always @(posedge clk) if (!reset) begin
    cycles<=cycles+1;
    if (cycles>12000) $fatal(1,"DX timeout");
    irsp<=fetch && iready;
    irid<=iid;
    if(fetch && iready) begin
      if(ia[31:16]!==16'h8000 || ia[1:0]!==0) $fatal(1,"bad fetch %h",ia);
      for(n=0;n<4;n=n+1) ir[n*8+:8]<=ram[ia[15:0]+n];
      $display("I %d %h",cycles,ia);
    end
    drsp<=request && dready;
    drid<=did;
    if(request && dready) begin
      if(da[31:16]!==16'h8000) $fatal(1,"bad data %h",da);
`ifdef SV39
      if(dut.LsuCachelessPlugin_logic_bus_cmd_payload_amoEnable) $fatal(1,"AMO");
`endif
      $display("D %d %h %h %h",cycles,da,store,mask);
      for(n=0;n<X/8;n=n+1) begin
        dr[n*8+:8]<=ram[base[15:0]+n];
        if(store && mask[n]) ram[base[15:0]+n]<=wd[n*8+:8];
      end
    end
    if(dut.WhiteboxerPlugin_logic_commits_ports_0_valid) begin
      $display("R %h %h %h %h",dut.WhiteboxerPlugin_logic_commits_ports_0_pc,
        dut.WhiteboxerPlugin_logic_commits_ports_0_uop,wb?rd:5'd0,wb && rd!=0?data:{X{1'b0}});
      if(wb && rd==31 && data=='h6ab) $finish;
    end
  end
endmodule

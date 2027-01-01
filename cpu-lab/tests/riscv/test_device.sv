// One CPU and byte-addressable RAM. No architectural oracle inside the bench.
module test_device;
  localparam X = `XLEN;
  localparam [X-1:0] BASE = 'h80000000;
  reg clk=0, rst=1, redirect=0, invalidate=0;
  reg [X-1:0] target=0;
  wire iv, dv, dw, retire, retire1, exception, prediction, miss, hit, boundary;
  wire [X-1:0] ia, da, wd, pc, pc1, data, data1, tval;
  wire [31:0] insn, insn1;
  wire [4:0] rd, rd1;
  wire [5:0] cause;
  wire [1:0] ds;
  reg [7:0] ram[0:65535];
  reg [31:0] random_state = `SEED;
  wire ir = $test$plusargs("FAST") || random_state[0] || random_state[3];
  wire dr = $test$plusargs("FAST") || (random_state[4] && random_state[1]);
  reg [31:0] idata;
  reg [X-1:0] rdata;
  integer fault=0, turn=0;
  wire ipage = (fault==1 && ia==BASE+4);
  wire ifault = (fault==2 && ia==BASE+4);
  wire dfault = fault==3;
  wire dpage = fault==4;
  V1 dut(.clk, .rst, .boot(BASE),
      .iv, .ia, .ir, .idata, .ifault, .ipage,
      .dv, .da, .dw, .ds, .wd, .dr, .rdata, .dfault, .dpage,
      .retire, .pc, .insn, .rd, .data, .retire1, .pc1, .insn1, .rd1, .data1,
      .exception, .cause, .tval, .redirect, .target, .invalidate,
      .prediction, .miss, .hit, .boundary,
      .sys_ok(1'b0), .sys_data({X{1'b0}}),
      .fp_ok(1'b0), .fp_store({X{1'b0}}), .fp_write_x(1'b0), .fp_result({X{1'b0}}));
  integer cycles, k, pairs=0, predictions=0, misses=0, hits=0, reads=0, stalls=0;
  reg iwait=0, dwait=0;
  reg [5:0] held_cause;
  reg [X-1:0] held_pc, held_tval;
  reg [X-1:0] saved_ia, saved_da, saved_wd;
  reg [2:0] saved_mode;
  task automatic trace(input [X-1:0] p, input [31:0] i, input [4:0] r, input [X-1:0] d);
    begin
      if ((^p===1'bx) || (^i===1'bx) || (^r===1'bx) || (r!=0 && ^d===1'bx))
        $fatal(1,"unknown commit");
      $display("R %h %h %h %h",p,i,r,r!=0 ? d : {X{1'b0}});
    end
  endtask
  initial begin
    if (!$value$plusargs("FAULT=%d",fault)) fault=0;
    if (!$value$plusargs("TURN=%d",turn)) turn=0;
    for (k=0;k<65536;k=k+1) ram[k]=0;
    $readmemh("image.hex",ram,0,`LAST);
    #2 clk=1; #2 clk=0; rst=0;
    for (cycles=0;cycles<100000;cycles=cycles+1) begin
      #2;
      for(k=0;k<4;k=k+1) idata[k*8+:8]=ram[ia[15:0]+k];
      for(k=0;k<X/8;k=k+1) rdata[k*8+:8]=ram[da[15:0]+k];
      #2;
      if (fault==5 && boundary && reads==1) begin
        invalidate=1;
        {ram[3],ram[2],ram[1],ram[0]}=32'h00100073;
      end
      if (turn!=0 && boundary && pc==BASE+turn) begin
        target=BASE+turn+4;
        redirect=1;
        turn=0;
      end
      #2;
      if (invalidate && hit) $fatal(1,"stale hit during invalidation");
      if (boundary && (iv || dv || retire || retire1 || exception || dut.sys))
        $fatal(1,"interrupt boundary overlaps an effect");
      if (iwait && !(iv && ia==saved_ia)) $fatal(1,"changed stalled fetch");
      if (dwait && !(dv && da==saved_da && wd==saved_wd && {dw,ds}==saved_mode))
        $fatal(1,"changed stalled memory request");
      iwait=iv && !ir;
      dwait=dv && !dr;
      saved_ia=ia;
      saved_da=da;
      saved_wd=wd;
      saved_mode={dw,ds};
      if(iwait || dwait) stalls=stalls+1;
      if(iv && ir) reads=reads+1;
      if(hit) hits=hits+1;
      if(prediction) predictions=predictions+1;
      if(miss) misses=misses+1;
      if(iv && (ia[1:0]!=0 || ia<BASE || ia>=BASE+65536)) $fatal(1,"bad fetch");
      if(dv && dr && !dpage && !dfault) begin
        if(!retire || da<BASE || da>=BASE+65536) $fatal(1,"bad transfer");
        if(dw) begin
          $display("S %h %h %h",da,ds,wd);
          for(k=0;k<(1<<ds);k=k+1) ram[da[15:0]+k]=wd[k*8+:8];
        end
      end
      if(retire) trace(pc,insn,rd,data);
      if(retire1) begin
        if(!retire) $fatal(1,"bad prefix");
        $display("P %h %h",pc,pc1);
        trace(pc1,insn1,rd1,data1);
        pairs=pairs+1;
      end
      if(exception) begin
        if(retire || retire1 || rd!=0 || rd1!=0) $fatal(1,"imprecise trap");
        $display("T %h %h %h",pc,cause,tval);
        $display("END %0d %0d %0d %0d %0d %0d %0d",cycles,pairs,predictions,misses,hits,reads,stalls);
        held_cause=cause;
        held_tval=tval;
        held_pc=pc;
        repeat(4) begin
          #2 clk=1; #2 clk=0;
          fault=0;
          random_state=32'hffffffff;
          #2;
          if(!exception || retire || retire1 || iv || dv || cause!==held_cause ||
             tval!==held_tval || pc!==held_pc) $fatal(1,"lost or replayed pending trap");
        end
        redirect=1;
        target=BASE+64;
        #2 clk=1; #2 clk=0;
        redirect=0;
        #2;
        if(exception || !boundary || pc!==BASE+64) $fatal(1,"trap recovery failed");
        $finish;
      end
      #2 clk=1; #2 clk=0;
      redirect=0;
      invalidate=0;
      random_state={random_state[30:0],random_state[31]^random_state[21]^random_state[1]^random_state[0]};
    end
    $fatal(1,"timeout");
  end
endmodule

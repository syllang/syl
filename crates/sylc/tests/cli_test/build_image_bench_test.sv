module bench;
  reg [1:0] addr;
  wire [7:0] q;
  Rom dut(.addr(addr), .q(q));
  integer i;
  initial begin
    for (i=0; i<4; i=i+1) begin
      addr = i;
      #1;
      $display("word %h", q);
    end
  end
endmodule

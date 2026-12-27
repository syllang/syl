// Use the iCE40 cell models' power-up values. Never press the button here.
module IcebreakerPowerTest;
    reg clk = 0;
    wire tx, led_n, error_n;
    IcebreakerLogger dut(.clk(clk), .button_n(1'b1), .tx(tx), .led_n(led_n), .error_n(error_n));

    task step(input expected_tx);
        begin
            #1 clk = 1;
            #1 clk = 0;
            if ({tx, led_n, error_n} !== {expected_tx, 2'b11})
                $fatal(1, "cold start mismatch at %0t", $time);
        end
    endtask

    task send(input [7:0] data);
        integer i;
        begin
            repeat (104) step(0);
            for (i = 0; i < 8; i = i + 1)
                repeat (104) step(data[i]);
            repeat (105) step(1);
        end
    endtask

    initial begin
        repeat (2 + 131072 + 1) step(1);
        send("S");
        send("Y");
        send(8'h00);
        send(8'hff);
        $display("PASS IcebreakerLogger mapped cold start");
        $finish;
    end
endmodule

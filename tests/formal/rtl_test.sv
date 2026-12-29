`timescale 1ns/1ns
// Use only the external pins. The two builds share this bench and stimulus.
module Tb;
    reg clk, rst, up_valid, down_ready;
    reg [7:0] up_payload;
    wire up_ready, down_valid;
    wire [7:0] down_payload;
    CheckedSkid CheckedSkid(
        .clk(clk), .rst(rst),
        .up_valid(up_valid), .up_ready(up_ready), .up_payload(up_payload),
        .down_valid(down_valid), .down_ready(down_ready), .down_payload(down_payload)
    );

    integer input_file, cycle;
    time rising_tick;
    string wave;

    task sample;
        $display("PINS %0d %0d %b %b %b %b %b %b %b %b",
                 cycle, rising_tick, clk, rst, up_valid, up_ready, up_payload,
                 down_valid, down_ready, down_payload);
    endtask

    initial begin
        input_file = $fopen("stimulus.txt", "r");
        if (!input_file || !$value$plusargs("wave=%s", wave))
            $fatal(1, "missing stimulus or waveform destination");
        $dumpfile(wave);
        $dumpvars(0, CheckedSkid.clk, CheckedSkid.rst,
                  CheckedSkid.up_valid, CheckedSkid.up_ready, CheckedSkid.up_payload,
                  CheckedSkid.down_valid, CheckedSkid.down_ready, CheckedSkid.down_payload);
        clk = 0;
        cycle = 0;
        while (!$feof(input_file)) begin
            if ($fscanf(input_file, "%b %b %b %b\n", rst, up_valid, up_payload, down_ready) != 4)
                $fatal(1, "invalid drive row");
            cycle = cycle + 1;
            #1;
            rising_tick = $time;
            sample();
            clk = 1;
            #1; // Observe nonblocking updates before lowering the clock.
            sample();
            clk = 0;
            #1;
        end
        $fclose(input_file);
        $finish;
    end
endmodule

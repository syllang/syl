// Test both a floating bus and one with external pull-ups. Check actual Z
// as well as the resolved level with a target holding either wire low.
module I2cPadsTest;
    reg pullups;
    reg [1:0] controller_low, target_low;
    tri [1:0] pins;
    wire [1:0] sensed;

    I2cPads pads(
        .scl(pins[1]), .sda(pins[0]),
        .scl_low(controller_low[1]), .sda_low(controller_low[0]),
        .scl_in(sensed[1]), .sda_in(sensed[0])
    );
    for (genvar i = 0; i < 2; ++i) begin
        assign (pull1, pull0) pins[i] = pullups ? 1'b1 : 1'bz;
        assign pins[i] = target_low[i] ? 1'b0 : 1'bz;
    end

    initial begin
        for (int pattern = 0; pattern < 32; ++pattern) begin
            {pullups, controller_low, target_low} = pattern[4:0];
            #1;
            for (int i = 0; i < 2; ++i) begin
                if (pins[i] !== (controller_low[i] || target_low[i] ? 1'b0 : pullups ? 1'b1 : 1'bz))
                    $fatal(1, "wrong pin level at pattern %b", pattern[4:0]);
                if (sensed[i] !== pins[i])
                    $fatal(1, "wrong readback at pattern %b", pattern[4:0]);
            end
        end
        $display("PASS I2cPads");
    end
endmodule

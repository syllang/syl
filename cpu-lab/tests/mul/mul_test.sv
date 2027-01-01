module mul_test;
    reg clk = 0;
    reg rst, req_valid, rsp_ready, kill_valid, stall, flush;
    reg [31:0] req_lhs, req_rhs, req_token, kill_token;
    wire req_ready, rsp_valid;
    wire [31:0] rsp_token, rsp_value;
    reg expected_ready, expected_valid;
    reg [31:0] expected_token, expected_value;
    integer vectors, fields, pulse, row, cycle;
    string vector_path;
    string vcd_path;

    KillableMulLo dut (.*);

    initial begin
        if (!$value$plusargs("vectors=%s", vector_path))
            $fatal(1, "Pass +vectors=PATH");
        if ($value$plusargs("vcd=%s", vcd_path)) begin
            $dumpfile(vcd_path);
            $dumpvars(0, mul_test);
        end
        vectors = $fopen(vector_path, "r");
        if (!vectors)
            $fatal(1, "Cannot open %s", vector_path);

        row = 0;
        cycle = 0;
        while (!$feof(vectors)) begin
            fields = $fscanf(vectors, "%d %d %d %d %d %d %d %h %h %h %h %d %d %h %h\n",
                pulse, rst, req_valid, rsp_ready, kill_valid, stall, flush,
                req_lhs, req_rhs, req_token, kill_token,
                expected_ready, expected_valid, expected_token, expected_value);
            if (fields != 15)
                $fatal(1, "Malformed vector row %0d", row);
            #2;
            if (pulse) begin
                clk = 1;
                cycle = cycle + 1;
                #2;
            end
            if (req_ready !== expected_ready || rsp_valid !== expected_valid ||
                    (expected_valid && (rsp_token !== expected_token || rsp_value !== expected_value)))
                $fatal(1, "Mismatch at row %0d cycle %0d pulse %0d: actual ready=%b valid=%b token=%h value=%h; expected ready=%b valid=%b token=%h value=%h",
                    row, cycle, pulse, req_ready, rsp_valid, rsp_token, rsp_value,
                    expected_ready, expected_valid, expected_token, expected_value);
            clk = 0;
            #2;
            row = row + 1;
        end
        $display("RTL PASS %0d samples (%0d rising edges)", row, cycle);
        $fclose(vectors);
        $finish;
    end
endmodule

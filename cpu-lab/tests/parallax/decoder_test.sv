module decoder_test;
    reg [31:0] insn;
    wire legal, is_mul, is_control, is_load, is_store, is_idle, signed_load;
    wire [4:0] src_a, src_b, dest;
    wire [1:0] size;
    wire [31:0] imm;
    LaDecode dut(.*);

    wire valid, writes, ctrl, sign_ld, exc;
    wire [4:0] a, b, rd, op;
    wire [1:0] width;
    wire [31:0] offset;
    LA32RSimpleDecoder reference_decoder(
        .io_instruction(insn), .io_pcIn(32'h80000000),
        .io_decodedUop_isValid(valid), .io_decodedUop_hasDecodeException(exc),
        .io_decodedUop_writeArchDestEn(writes), .io_decodedUop_archDest_idx(rd),
        .io_decodedUop_archSrc1_idx(a), .io_decodedUop_archSrc2_idx(b),
        .io_decodedUop_isBranchOrJump(ctrl), .io_decodedUop_imm(offset),
        .io_decodedUop_memCtrl_isSignedLoad(sign_ld), .io_decodedUop_memCtrl_size(width),
        .io_decodedUop_uopCode(op)
    );

    integer n, sample, count;
    reg [14:0] fields;
    initial begin
        count = 0;
        for (n = 0; n < 131072; n = n + 1) begin
            for (sample = 0; sample < 3; sample = sample + 1) begin
                case (sample)
                    0: fields = 0;
                    1: fields = 32767;
                    2: fields = n * 97 + 413;
                endcase
                insn = {n[16:0], fields};
                #1;
                if ({legal, !legal, src_a, src_b, dest, |dest, is_mul, is_control,
                        is_load, is_store, is_idle, signed_load, imm} !==
                    {valid, exc, a, b, rd, writes, op == 4, ctrl,
                        op == 6, op == 7, op == 23, sign_ld, offset} ||
                    ((is_load || is_store) && size !== width))
                    $fatal(1, "decoder mismatch %08h legal=%b/%b op=%d imm=%h/%h", insn, legal, valid, op, imm, offset);
                count = count + legal;
            end
        end
        $display("PASS decoder 393216 encodings (%0d valid)", count);
        $finish;
    end
endmodule

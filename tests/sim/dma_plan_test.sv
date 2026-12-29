// Independent combinational specification. Yosys proves ok for all three
// 32-bit inputs. Distance and the last byte replace exclusive end arithmetic.
module DmaPlanTest(
    input [31:0] src, dst, length,
    output ok
);
    wire [34:0] fault;
    wire [6:0] size;
    wire [31:0] bytes = {25'd0, size};
    wire [3:0] last, mask;
    ValidateTransfer check_job(.job({src, dst, length, 16'h8000}), .fault(fault));
    PlanBurst plan(.src(src), .dst(dst), .remaining(length), .burst({size, last, mask}));

    wire [31:0] distance = src < dst ? dst - src : src - dst;
    wire [31:0] offset = length - 1;
    wire [34:0] expected =
        length == 0 ? {3'd1, 32'd0} :
        src[1:0] != 0 ? {3'd2, src} :
        dst[1:0] != 0 ? {3'd2, dst} :
        offset > ~src ? {3'd3, src} :
        offset > ~dst ? {3'd3, dst} :
        distance != 0 && distance < length ? {3'd4, dst} : 35'd0;

    // Reconstruct the valid bytes from AxLEN and WSTRB. Full-width reads
    // include the padding of a partial last word in the 4 KiB check.
    wire [31:0] full_bytes = {26'd0, last, 2'b00};
    wire [31:0] tail = mask == 1 ? 1 : mask == 3 ? 2 : mask == 7 ? 3 : mask == 15 ? 4 : 0;
    wire [31:0] src_end = src + full_bytes + 3;
    wire [31:0] dst_end = dst + full_bytes + 3;
    wire safe = tail != 0 && bytes == full_bytes + tail && bytes <= length &&
                src_end[31:12] == src[31:12] && dst_end[31:12] == dst[31:12];
    wire maximal = bytes == length || (mask == 15 &&
                   (last == 15 || src_end[11:0] == 4095 || dst_end[11:0] == 4095));
    assign ok = fault == expected && (expected != 0 || (safe && maximal));
endmodule

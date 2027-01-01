// Pure wiring. The compiler distinguishes Clock from Clock<D>, so the
// common rising edge is bound here, without introducing a second clock.
module System (
    input clk, rst,
    input [31:0] boot_pc, stop_pc,
    output fetch, halted, fault, retire, trap,
    output [31:0] token, pc, insn, next_pc, result,
    output [4:0] rd,
    output cmd_valid, cmd_ready, cmd_write, rsp_valid, rsp_ready, rsp_err,
    output [7:0] cmd_id, rsp_id,
    output [31:0] cmd_addr, cmd_data, rsp_data,
    output [3:0] cmd_mask,
    input start,
    input [7:0] channel,
    input [31:0] src, dst,
    input [15:0] words,
    output ready, dma_error,
    output [1:0] busy, done,
    output dma_req, dma_rsp, dma_write,
    output [7:0] dma_id, dma_return,
    output [31:0] dma_addr, dma_data, dma_value,
    output ram_valid, ram_bank, ram_write,
    input ram_ready, ram_err,
    output [19:0] ram_word,
    output [3:0] ram_mask,
    output [31:0] ram_wdata,
    input [31:0] ram_rdata,
    output tx_valid, rx_ready,
    input tx_ready, rx_valid,
    output [7:0] tx_data,
    input [7:0] rx_data
);
    SystemHost processor(.*);
    BoardIo fabric(.*);
endmodule

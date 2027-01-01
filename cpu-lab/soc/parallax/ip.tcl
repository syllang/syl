# Run only in an empty output directory. No hardware manager or programming.
if {$argc < 1} {error "expected FPGA part"}
set part [lindex $argv 0]
set_param general.maxThreads 2
set_part $part
set output [file normalize ip/parallax_ip.srcs/sources_1/ip]
file mkdir $output
create_ip -dir $output -name clk_wiz -version 6.0 -vendor xilinx.com -library ip -module_name clk_wiz_0
set_property -dict [list CONFIG.PRIM_IN_FREQ 50.000 CONFIG.CLKOUT1_REQUESTED_OUT_FREQ 150.000 \
    CONFIG.USE_RESET true CONFIG.USE_LOCKED true] [get_ips clk_wiz_0]
create_ip -dir $output -name mult_gen -version 12.0 -vendor xilinx.com -library ip -module_name mult_gen_0
set_property -dict [list CONFIG.PortAWidth 32 CONFIG.PortBWidth 32 \
    CONFIG.PortAType Signed CONFIG.PortBType Signed CONFIG.Multiplier_Construction Use_Mults \
    CONFIG.CLK_INTF.FREQ_HZ 150000000 CONFIG.PipeStages 6 CONFIG.ClockEnable false] [get_ips mult_gen_0]
generate_target all [get_ips]
foreach obj [get_ips] {
    report_property -file $obj.properties $obj
    synth_ip $obj
}

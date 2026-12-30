# OOC only. No pin constraints, IP generation, bitstream or hardware connection.
set_param general.maxThreads 2
set top [lindex $argv 0]
set part xc7a200tfbg676-2
read_verilog normalized.v
read_xdc clock.xdc
synth_design -top $top -mode out_of_context -part $part
opt_design
place_design
route_design
report_route_status -file route.rpt
report_utilization -file util.rpt
report_timing_summary -report_unconstrained -file timing.rpt
report_clock_interaction -file clocks.rpt
check_timing -verbose -file checks.rpt
report_drc -file drc.rpt
set result [open critical.txt w]
foreach delay_type {max min} {
    set critical [get_timing_paths -delay_type $delay_type -max_paths 1]
    if {[llength $critical] != 1} { error "missing $delay_type path" }
    puts $result "$delay_type [get_property SLACK $critical] [get_property STARTPOINT_PIN $critical] [get_property ENDPOINT_PIN $critical]"
}
close $result

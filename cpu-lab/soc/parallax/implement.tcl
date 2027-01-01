# Separate from ip.tcl to allow reuse of the generated XCI and DCP files.
# Args: part, IP output directory, board simulation directory, optional XDC.
if {$argc != 3 && $argc != 4} {error "expected PART IP_DIR RTL_DIR ?XDC?"}
lassign $argv part ip rtl board
set_param general.maxThreads 2
set src [file dirname [info script]]
source [file join $src checks.tcl]
set_part $part
foreach name {clk_wiz_0 mult_gen_0} {
    read_ip [file join $ip ip parallax_ip.srcs sources_1 ip $name $name.xci]
}
read_verilog -sv [list [file join $rtl core.v] [file join $rtl peripherals.v] \
    [file join $src thinpad_top.sv]]
# The Clocking Wizard XDC defines the primary clock and generated clocks.
if {$board ne ""} {
    check_image $rtl
    read_xdc $board
} else {
    puts "EXPLORATORY: device only, no PCB pin assignment or external timing"
}
synth_design -top thinpad_top -part $part -retiming
write_checkpoint synth.dcp
report_utilization -hierarchical -file synth_util.rpt
if {![llength [get_cells -hier -filter {REF_NAME == DSP48E1}]]} {
    error "no DSP48E1, verify board multiplier selection"
}
if {$board ne ""} {
    foreach port [get_ports] {
        if {[get_property PACKAGE_PIN $port] eq "" || [get_property IOSTANDARD $port] eq "DEFAULT"} {
            error "missing pin or electrical constraint for $port"
        }
    }
}
opt_design
place_design
phys_opt_design -directive Explore
write_checkpoint placed.dcp
route_design
write_checkpoint routed.dcp
report_route_status -file route.rpt
report_utilization -file util.rpt
report_drc -file drc.rpt
report_clocks -file clocks.rpt
report_clock_interaction -file interaction.rpt
report_timing_summary -delay_type min_max -report_unconstrained -file timing.rpt
check_timing -verbose -file check.rpt
if {$board ne ""} {
    check_delays check.rpt
    if {[llength [get_drc_violations -filter {SEVERITY == "Error" || SEVERITY == "Critical Warning"}]]} {
        error "critical or fatal DRC violation"
    }
    foreach delay {min max} {
        set p [get_timing_paths -delay_type $delay -max_paths 1]
        if {![llength $p] || [get_property SLACK $p] < 0} {error "$delay timing failed"}
    }
}

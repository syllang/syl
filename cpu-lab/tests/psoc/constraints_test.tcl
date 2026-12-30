# The exploratory build has no PCB delays and must fail the board gate.
if {$argc != 2} {error "expected simulation and implementation directories"}
lassign $argv rtl physical
source [file join [file dirname [info script]] ../../soc/parallax/checks.tcl]
check_image $rtl
if {![catch {check_delays [file join $physical check.rpt]} why] ||
    ![string match "missing or partial input delays*" $why]} {
    error "failed to reject exploratory constraints, observed $why"
}
puts "PASS exploratory report rejected"

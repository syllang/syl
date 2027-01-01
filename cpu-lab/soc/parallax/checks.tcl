proc check_image {rtl} {
    set sim [open [file join $rtl result.json] r]
    set result [read $sim]
    close $sim
    if {![regexp {"divisor": 15625[,\n]} $result] || ![regexp {"mode": "normalized"} $result]} {
        error "requires the full-rate normalized simulation"
    }
}

proc check_delays {path} {
    set checks [open $path r]
    set report [read $checks]
    close $checks
    foreach kind {input output} {
        set missing [format {There are [1-9][0-9]* [^\n]* (no|partial) %s delay specified} $kind]
        if {[string first "no $kind delay specified" $report] < 0 ||
            [regexp $missing $report]} {
            error "missing or partial $kind delays, inspect check.rpt"
        }
    }
}

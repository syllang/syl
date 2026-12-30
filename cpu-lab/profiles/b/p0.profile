host P0
use la 1
use fx 1
use mul 1
offer rf read 2 0 exclusive 0
offer wb write 1 0 queue 0
install product la.MUL mul.pipe pipe
install quotient la.DIV fx.div iter
install low la.ADD4 fx.add4 early0
install high la.ADD4 fx.add4 early1
install left la.CFU0 fx.counter cmd0
install right la.CFU1 fx.counter cmd1

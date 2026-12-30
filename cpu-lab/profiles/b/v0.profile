host V0
use rv 1
use fx 1
use mul 1
offer rf read 4 0 exclusive 0
offer wb write 1 0 queue 0
install product rv.MUL mul.pipe pipe
install quotient rv.DIV fx.div iter
install low rv.ADD4 fx.add4 early0
install high rv.ADD4 fx.add4 early1
install left rv.CFU0 fx.counter cmd0
install right rv.CFU1 fx.counter cmd1

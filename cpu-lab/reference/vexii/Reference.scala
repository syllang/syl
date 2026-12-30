package vexiiriscv

import spinal.core.SpinalConfig
import vexiiriscv.execute.{IntAluPlugin, SimdAddPlugin}

object Reference extends App {
  val output = args.head
  val profiles = Seq(
    ("single", 1, None),
    ("dual", 2, None),
    ("cfu", 1, None),
    ("single_add4", 1, Some("early0")),
    ("dual_add4_0", 2, Some("early0")),
    ("dual_add4_1", 2, Some("early1"))
  )
  for ((name, width, add4) <- profiles) {
    val p = new ParamSimple()
    p.addISA("m")
    p.decoders = width
    p.lanes = width
    p.withCfu = name == "cfu"
    p.fixIsaParams()
    println(s"PROFILE $name ${p.getName()} ADD4=$add4 CFU=${p.withCfu}")
    SpinalConfig(targetDirectory = s"$output/$name").generateVerilog {
      val plugins = p.plugins()
      add4.foreach { target =>
        val layers = plugins.collect {
          case alu: IntAluPlugin if alu.layer.name == target => alu.layer
        }
        require(layers.size == 1 && !p.withCfu)
        plugins += new SimdAddPlugin(layers.head)
      }
      ParamSimple.setPma(plugins)
      VexiiRiscv(plugins)
    }
  }
}

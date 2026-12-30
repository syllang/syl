package vexiiriscv.dx

import spinal.core.SpinalConfig
import vexiiriscv.{ParamSimple, VexiiRiscv}

object Profiles extends App {
  val Array(profile, output) = args
  val p = new ParamSimple()
  p.addISA("m")
  profile match {
    case "V1" =>
      p.addISA("c")
      p.withBtb = true
      p.bootMemClear = true
    case "V2" | "PRIV" =>
      p.xlen = 64
      p.addISA("a", "s", "u")
      p.pmpParam.pmpSize = 16
    case _ => sys.error(s"unknown profile $profile")
  }
  p.fixIsaParams()
  println(s"DX $profile ${p.getName()}")
  SpinalConfig(targetDirectory = output).generateVerilog {
    val plugins = p.plugins()
    ParamSimple.setPma(plugins)
    VexiiRiscv(plugins)
  }
}

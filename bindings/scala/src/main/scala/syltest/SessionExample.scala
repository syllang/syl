package syltest

import java.nio.file.Path

/** Run from bindings/scala or pass the repository root as the third argument. */
object SessionExample:
  def main(args: Array[String]): Unit =
    require(args.length == 2 || args.length == 3, "usage: record|record-failure|verify FILE [ROOT]")
    val path = Path.of(args(1))
    val root = Path.of(args.lift(2).getOrElse("../..")).toAbsolutePath.normalize()
    val design = Design("examples/formal/checked_skid.syl", "CheckedSkid", cwd = root)
    args(0) match
      case "verify" =>
        val report = design.replaySession(path)
        val outcome = report.failure.map(_.code).getOrElse("pass")
        println(s"verified ${report.requests} requests at cycle ${report.cycle}, $outcome")
      case "record" | "record-failure" =>
        val fail = args(0) == "record-failure"
        try
          design.sim(record = Some(path)) { dut =>
            dut.reset(drive = Map("up_valid" -> 0, "up_payload" -> 0, "down_ready" -> 0))
            for word <- Seq(17, 34) do
              dut.step(drive = Map("up_valid" -> 1, "up_payload" -> word))
            val head = dut / "buffered" / "head"
            val tail = dut / "buffered" / "tail"
            println(s"head=${head.peek().bits} tail=${tail.peek().bits}")
            head.expect(17)
            tail.expect(34)
            (dut / "buffered" / "full").expect(!fail)
            require(!fail, "the deliberate mismatch did not occur")
          }
        catch
          case e: SimulationFailure if fail && e.code == "mismatch" &&
              e.path.contains("buffered.full") && e.actual.contains("1") && e.expected.contains("0") =>
            println(s"recorded ${e.getMessage}")
      case _ => throw IllegalArgumentException("expected record, record-failure or verify")

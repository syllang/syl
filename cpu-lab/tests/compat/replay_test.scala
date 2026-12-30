package syltest

import java.nio.file.Path
import scala.util.Try

class CPUReplayTest extends munit.FunSuite:
  test("verify Python receipts across compilers and reject divergent replies") {
    val root = Path.of(sys.env("SYL_RECEIPTS"))
    val mul = Design("killable_mul_lo.syl", "KillableMulLo",
      params = Map("WIDTH" -> 32, "LATENCY" -> 1), cwd = root)
    for label <- Seq("main", "multiclock") do
      val report = mul.replaySession(root.resolve(s"$label.jsonl"))
      assert(report.cycle == 6 && report.failure.isEmpty)
    assert(Try(mul.replaySession(root.resolve("main.changed.jsonl"))).isFailure)
    val fifo = Design("fifo.syl", "AsyncFifo",
      params = Map("T_WIDTH" -> 8, "DEPTH" -> 4), cwd = root)
    val grouped = Try(fifo.replaySession(root.resolve("fifo.jsonl")))
    if sys.env("SYL_GROUPS") == "1" then
      val report = grouped.get
      assert(report.cycle == 15 && report.failure.isEmpty)
      assert(Try(fifo.replaySession(root.resolve("fifo.changed.jsonl"))).isFailure)
    else assert(grouped.isFailure)
  }

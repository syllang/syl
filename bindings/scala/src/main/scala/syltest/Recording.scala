package syltest

import java.io.BufferedWriter
import java.nio.charset.StandardCharsets.UTF_8
import java.nio.file.{Files, Path, StandardOpenOption}
import scala.util.Using
import scala.util.control.NonFatal
import tools.jackson.databind.JsonNode

/** A nonempty failure here means that the recorded failure reproduced exactly. */
final case class ReplayReport(requests: Long, steps: Long, cycle: Long,
                              failure: Option[SimulationFailure])

private[syltest] final class Recorder private (out: BufferedWriter) extends AutoCloseable:
  private var total = 0L
  private def write(row: JsonNode): Unit =
    out.write(Json.render(row))
    out.write(10)
    out.flush()

  def accepted(request: JsonNode, reply: JsonNode): Unit =
    write(Json.obj().set("request", request).set("reply", reply))
    total += 1

  // Write the footer only after a verified process exit.
  def finish(): Unit = write(Json.obj().put("end", total))
  override def close(): Unit = out.close()

private[syltest] object Recorder:
  def header(ready: JsonNode): JsonNode =
    Json.obj().put("kind", "syltest.session").put("schema_version", 1).set("ready", ready)

  def create(path: Path, ready: JsonNode): Recorder =
    val recorder = new Recorder(Files.newBufferedWriter(path, UTF_8, StandardOpenOption.CREATE_NEW))
    try
      recorder.write(header(ready))
      recorder
    catch
      case error: Throwable =>
        recorder.close()
        throw error

private[syltest] object Replay:
  import Protocol.*

  // Restrict playback to the five interaction types. A recording never gets
  // to launch a program, close a session or submit an unverified extra step.
  private def validate(req: JsonNode): Unit =
    def names(k: String): Unit =
      val list = entries(field(req, k)).map(text)
      check(list.length <= 4096 && list.distinct.size == list.size && list.forall(_.nonEmpty),
        s"invalid $k list")
    def range(k: String, low: Long, high: Long): Unit =
      if req.has(k) then
        val n = count(req, k)
        check(n >= low && n <= high, s"invalid $k")
    val allowed = string(req, "op") match
      case "step" =>
        for k <- Seq("drive", "expect") if req.has(k) do
          val values = field(req, k)
          val paths = keys(values)
          check(paths.size <= 4096 && !paths.contains(""), s"invalid $k map")
          paths.foreach(p => logic(values.get(p)))
        for k <- Seq("read", "clocks") if req.has(k) do names(k)
        range("repeat", 1, 100000)
        Set("drive","expect","read","clocks","repeat")
      case "peek" =>
        names("read")
        Set("read")
      case "memory" =>
        nonempty(req,"path")
        check(count(req,"address") <= 0xffffffffL, "invalid word address")
        range("count",1,256)
        Set("path","address","count")
      case "describe" =>
        names("paths")
        Set("paths")
      case "signals" =>
        if req.has("prefix") then string(req,"prefix")
        range("offset",0,Long.MaxValue)
        range("limit",1,256)
        Set("prefix","offset","limit")
      case other => throw ReplayError(s"invalid recorded operation $other")
    check(keys(req).subsetOf(allowed + "op"), "unexpected request field")

  def verify(design: Design, path: Path): ReplayReport =
    var exchanges = 0L
    try
      Using.resource(Files.newInputStream(path)) { file =>
        val lines = Frames(file)
        design.sim() { dut =>
          check(lines.next() == Recorder.header(dut.greeting), "session greeting differs")
          var failure = Option.empty[SimulationFailure]
          var row = lines.next()
          while !row.has("end") do
            check(failure.isEmpty && keys(row) == Set("request","reply"), "invalid exchange order")
            val request = field(row, "request")
            validate(request)
            val reply = field(row,"reply")
            check(reply.isObject, "missing recorded reply")
            failure = dut.reproduce(request, reply)
            exchanges += 1
            row = lines.next()
          check(keys(row) == Set("end") && count(row,"end") == exchanges && lines.atEnd,
            "invalid exchange count or data after footer")
          ReplayReport(exchanges, dut.steps, dut.cycle, failure)
        }
      }
    catch
      case e: ReplayError => throw e
      case NonFatal(e) => throw ReplayError(s"replay after $exchanges exchanges: ${e.getMessage}", e)

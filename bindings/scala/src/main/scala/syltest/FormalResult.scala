package syltest

import java.nio.file.{Files, Path}
import java.security.MessageDigest
import java.util.HexFormat
import scala.jdk.CollectionConverters.*
import scala.util.control.NonFatal
import tools.jackson.databind.JsonNode
import tools.jackson.databind.node.ObjectNode

enum FormalStatus(val wire: String):
  case Proved extends FormalStatus("proved")
  case Bounded extends FormalStatus("bounded")
  case Covered extends FormalStatus("covered")
  case Failed extends FormalStatus("failed")
  case Unreached extends FormalStatus("unreached")
  case Unknown extends FormalStatus("unknown")
  case Timeout extends FormalStatus("timeout")
  case MissingTool extends FormalStatus("missing_tool")
  case Error extends FormalStatus("error")
  case Reproduced extends FormalStatus("reproduced")
  case Mismatch extends FormalStatus("mismatch")
  case Invalid extends FormalStatus("invalid")

final case class FormalFailure(
    path: String, cycle: Long, message: String, module: String,
    byteStart: Long, byteEnd: Long, propertiesSha256: Option[String]
)

/** A verified CLI report, including unsuccessful solver and replay outcomes. */
final class FormalResult private[syltest] (
    design: Design, val mode: String, val status: FormalStatus,
    val report: JsonNode, val exitCode: Int, val diagnostics: String,
    val outDir: Option[Path], val nativeStatus: Option[String],
    val failure: Option[FormalFailure], val counterexample: Option[Path]
):
  def expect(expected: FormalStatus): FormalResult =
    if status != expected then
      throw new AssertionError(s"$mode expected $expected, got $status in $outDir\n$diagnostics")
    this

  /** Replay only a solver failure independently confirmed by the native simulator. */
  def replay(vcd: Option[Path] = None, stimulusOut: Option[Path] = None): FormalResult =
    val witness = counterexample.getOrElse(throw FormalException("no reproduced counterexample"))
    val result = design.replay(witness, vcd, stimulusOut)
    if result.status == FormalStatus.Reproduced && result.failure != failure then
      throw FormalException("counterexample reproduced a different failure", result.diagnostics)
    result

private[syltest] final case class FormalResponse(raw: JsonNode, code: Int, stderr: String):
  import FormalStatus.*

  private def invalid(reason: String): Nothing =
    throw FormalException(s"inconsistent formal report: $reason", stderr, Some(code))

  private def verify(condition: Boolean, field: String): Unit =
    if !condition then invalid(field)

  private def text(node: JsonNode, key: String): String =
    val value = node.path(key)
    if !value.isString then invalid(key)
    value.stringValue()

  private def number(node: JsonNode, key: String): Long =
    val value = node.path(key)
    if !value.isIntegralNumber || !value.canConvertToLong then invalid(key)
    value.longValue()

  private def read(path: Path): JsonNode =
    try Json.parse(Files.readString(path))
    catch case NonFatal(e) => invalid(s"cannot read $path: ${e.getMessage}")

  private def savedInstance(design: Design, file: String): JsonNode =
    val saved = read(design.cwd.resolve(file))
    verify(number(saved, "schema_version") == 1 && text(saved, "mode") == "concrete", "instance")
    val top = text(raw, "top")
    if top != text(saved, "top") then
      // Moving a standalone source can change its module prefix. Only the
      // compiler can attest to the exact new name for this saved instance.
      val args = design.command("inspect") :+ "--json"
      val inspected = FormalCli.invoke(design, args, design.timeoutMs, None)
      verify(inspected.code == 0 && number(inspected.raw, "schema_version") == 1 &&
        top.nonEmpty && text(inspected.raw, "top") == top, "relocated instance top")
    saved

  private def checkTarget(design: Design, selected: JsonNode): Unit =
    val top = text(raw, "top")
    val params = selected.path("parameters")
    verify(params.isObject && top.nonEmpty && text(selected, "top") == top, "target")
    verify(params.values().asScala.forall { v =>
      v.isBoolean || (v.isIntegralNumber && v.bigIntegerValue().signum() >= 0 && v.bigIntegerValue().bitLength() <= 64)
    }, "parameter types")
    design.instance match
      case None =>
        verify(design.top == top, "top")
        design.params.foreach { (key, value) =>
          // Compare canonical JSON tokens to distinguish true from 1, retaining all u64 bits.
          verify(params.path(key).toString == value.toString, s"parameter $key")
        }
      case Some(path) =>
        val actual = savedInstance(design, path).path("parameters")
        verify(actual.isObject && params.size() == actual.size(), "instance parameters")
        actual.properties().asScala.foreach { entry =>
          val value = entry.getValue
          verify(value.isBoolean || (value.isString && value.stringValue().matches("[0-9]+")),
            s"invalid saved parameter ${entry.getKey}")
          val token = if value.isString then value.stringValue() else value.toString
          verify(params.path(entry.getKey).toString == token, s"instance parameter ${entry.getKey}")
        }

  private def verdict(mode: String): FormalStatus =
    verify(number(raw, "schema_version") == 1 && text(raw, "mode") == mode, "schema or mode")
    val name = text(raw, "status")
    val status = FormalStatus.values.find(_.wire == name).getOrElse(invalid("status"))
    val success = mode match
      case "prove" => Proved
      case "bmc" => Bounded
      case "cover" => Covered
      case "replay" => Reproduced
    val failures =
      if mode == "replay" then Set(Invalid, Mismatch, Error)
      else Set(Failed, Unknown, MissingTool, Timeout, Error) ++ Option.when(mode == "cover")(Unreached)
    verify(if status == success then code == 0 else failures(status) && code == 1, "status or exit code")
    status

  private def observation(node: JsonNode, witness: JsonNode): FormalFailure =
    val failure = node.path("failure")
    val cycle = number(failure, "cycle")
    val start = number(failure, "byte_start")
    val end = number(failure, "byte_end")
    verify(failure == witness.path("expected") && number(witness, "schema_version") == 1,
      "witness failure identity")
    verify(cycle > 0 && number(node, "stimulus_steps") == cycle && start >= 0 && end >= start,
      "failure cycle or source")
    FormalFailure(text(failure, "path"), cycle, text(failure, "message"), text(failure, "module"),
      start, end, Option.when(failure.has("properties_sha256"))(text(failure, "properties_sha256")))

  def job(job: FormalJob, mode: String, goal: JsonNode, document: Option[JsonNode]): FormalResult =
    val design = job.design
    val status = verdict(mode)
    checkTarget(design, raw)
    val dir = design.cwd.resolve(text(raw, "out_dir")).toAbsolutePath.normalize()
    verify(job.outDir.forall(p => dir == design.cwd.resolve(p).toAbsolutePath.normalize()), "out_dir")
    verify(text(raw, "engine") == "smtbmc" && text(raw, "solver") == job.solver &&
      number(raw, "depth") == job.depth && number(raw, "solver_depth") == job.depth + 1L &&
      number(raw, "timeout_seconds") == job.timeout, "solver settings")
    val expected = raw.deepCopy().asInstanceOf[ObjectNode]
    expected.remove("out_dir")
    verify(read(dir.resolve("result.json")) == expected, "saved result differs from stdout")
    val env = raw.path("environment")
    verify(text(env, "clock").nonEmpty, "clock")
    val streams = Json.arr()
    job.assumeStreams.sorted.foreach(s => streams.add(s))
    verify(env.path("hold_valid_and_payload_after_stall") == streams, "stream assumptions")
    val reset = env.path("synchronous_reset")
    val cycles = if reset.isNull then 0L else
      verify(text(reset, "port").nonEmpty && reset.path("active_high").isBoolean, "reset")
      number(reset, "cycles")
    verify(cycles == job.resetCycles.getOrElse(if reset.isNull then 0 else 1), "reset length")
    verify(raw.path("goal") == goal && Option(raw.get("properties")) == document, "properties or goal")
    val assertions = raw.path("assertions")
    verify(assertions.isArray && (!assertions.isEmpty || mode == "cover") &&
      assertions.values().asScala.forall(a => a.isString && a.stringValue().nonEmpty), "assertions")
    val names = assertions.values().asScala.map(_.stringValue()).toSet
    val hostNames = document.toSeq.flatMap(_.path("properties").values().asScala)
      .filter(p => text(p, "kind") == "assert").map(p => "property." + text(p, "name")).toSet
    verify(names.size == assertions.size() &&
      names.filter(_.matches("property[.][A-Za-z_][A-Za-z0-9_]*")) == hostNames, "host assertion set")
    val digest = document.map { doc =>
      val file = dir.resolve("properties.json")
      verify(read(file) == doc, "saved properties")
      HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(Files.readAllBytes(file)))
    }
    verify(digest == Option.when(raw.has("properties_sha256"))(text(raw, "properties_sha256")), "property digest")
    if status == Covered || status == Failed then
      val path = dir.resolve(text(raw, "solver_witness")).normalize()
      verify(path.startsWith(dir) && Files.isRegularFile(path), "solver witness")
    if status == Covered then
      val hit = number(raw, "cover_cycle")
      verify(hit > cycles && hit <= job.depth, "cover cycle")
    val native = raw.path("native_replay")
    verify(native.isMissingNode == (status != Failed), "native replay")
    val nativeStatus = Option.when(status == Failed)(text(native, "status"))
    val confirmed = nativeStatus.map {
      case "reproduced" => true
      case "unavailable" =>
        verify(!native.has("failure") && !native.has("counterexample") && !native.has("stimulus"),
          "unavailable replay carries a counterexample")
        false
      case _ => invalid("native status")
    }.getOrElse(false)
    val witness = Option.when(confirmed) {
      verify(text(native, "counterexample") == "counterexample.json" &&
        text(native, "stimulus") == "stimulus.json" && Files.isRegularFile(dir.resolve("stimulus.json")),
        "counterexample files")
      dir.resolve("counterexample.json")
    }
    val failure = witness.map { path =>
      val saved = read(path)
      Seq("top", "parameters", "environment", "properties").foreach { key =>
        verify(saved.path(key) == raw.path(key), s"counterexample $key")
      }
      val observed = observation(native, saved)
      verify(observed.propertiesSha256 == digest && observed.cycle <= job.depth &&
        names(observed.path), "counterexample assertion")
      observed
    }
    new FormalResult(design, mode, status, raw, code, stderr, Some(dir), nativeStatus, failure, witness)

  def replay(design: Design, path: Path): FormalResult =
    val status = verdict("replay")
    val failure = Option.when(status == Reproduced) {
      val saved = read(design.cwd.resolve(path))
      checkTarget(design, saved)
      observation(raw, saved)
    }
    verify(raw.has("failure") == failure.nonEmpty && !raw.has("native_replay"), "replay observation")
    if failure.isEmpty then
      design.instance match
        case Some(file) => savedInstance(design, file)
        case None => verify(text(raw, "top") == design.top, "top")
    new FormalResult(design, "replay", status, raw, code, stderr, None, None, failure, None)

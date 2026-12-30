package syltest

import scala.jdk.CollectionConverters.*
import tools.jackson.databind.JsonNode

final case class Port(name: String, width: Int, direction: String, clock: Boolean, reset: Option[String])
final case class Position(line: Long, character: Long)
final case class Source(uri: String, byteStart: Long, byteEnd: Long, start: Position, end: Position)
final case class SignalInfo(path: String, width: Int, kind: String, source: Option[Source])
final case class SignalPage(signals: Vector[SignalInfo], nextOffset: Option[Long])
final case class Sample(step: Long, cycle: Long, values: Map[String, LogicValue]):
  def apply(path: String): LogicValue = values(path)

final case class MemoryRead(
    path: String, canonicalPath: String, width: Int, depth: Long,
    address: Long, words: Vector[LogicValue]
) extends IndexedSeq[LogicValue]:
  def length: Int = words.length
  def apply(index: Int): LogicValue = words(index)

private[syltest] case class Messages(
    logs: Vector[String] = Vector.empty, logsTruncated: Boolean = false,
    warnings: Vector[SimWarning] = Vector.empty, warningsTruncated: Boolean = false
)

private[syltest] enum Answer:
  case Sampled(result: Sample, messages: Messages)
  case Discovered(page: SignalPage)
  case ReadMemory(result: MemoryRead)
  case Failed(error: SimulationFailure)

private[syltest] object Protocol:
  def check(valid: Boolean, message: => String): Unit =
    if !valid then throw ProtocolError(message)

  def field(node: JsonNode, key: String): JsonNode =
    Option(node.get(key)).getOrElse(throw ProtocolError(s"missing $key"))

  def text(node: JsonNode): String =
    check(node.isString, "expected a string")
    node.stringValue()

  def string(node: JsonNode, key: String): String = text(field(node, key))

  def flag(node: JsonNode, key: String): Boolean =
    val value = field(node, key)
    check(value.isBoolean, s"expected a boolean for $key")
    value.booleanValue()

  def number(node: JsonNode): Long =
    check(node.isIntegralNumber && node.canConvertToLong && node.longValue() >= 0,
      "expected a nonnegative integer in range")
    node.longValue()

  def count(node: JsonNode, key: String): Long = number(field(node, key))
  def positive(node: JsonNode, key: String): Int =
    val value = count(node, key)
    check(value > 0 && value <= Int.MaxValue, s"invalid $key")
    value.toInt

  def entries(node: JsonNode): Vector[JsonNode] =
    check(node.isArray, "expected an array")
    node.values().asScala.toVector

  def keys(node: JsonNode): Set[String] =
    check(node.isObject, "expected an object")
    node.propertyNames().asScala.toSet

  def nonempty(node: JsonNode, key: String): String =
    val value = string(node, key)
    check(value.nonEmpty, s"empty $key")
    value

  def logic(node: JsonNode): LogicValue =
    val bits = text(node)
    check(bits.nonEmpty && bits.forall("01xz".contains(_)), "invalid four-state word")
    LogicValue(bits)

  def greeting(node: JsonNode, design: Design): Map[String, Port] =
    check(count(node, "schema_version") == 1 && string(node, "event") == "ready",
      "expected a version 1 ready greeting")
    nonempty(node, "top")
    for hash <- Seq("source_sha256", "memory_sha256") do
      check(string(node, hash).matches("[0-9a-f]{64}"), s"invalid $hash in greeting")
    check(flag(node, "strict_unique") == design.strictUnique &&
      flag(node, "fail_on_x") == design.failOnX, "unexpected simulation options")
    val ports = entries(field(node, "ports")).map { p =>
      val direction = string(p, "direction")
      check(Set("in", "out", "inout")(direction), "invalid direction")
      val reset = Option(field(p, "reset")).filterNot(_.isNull).map(text)
      check(reset.forall(Set("high", "low")), "invalid reset polarity")
      val name = nonempty(p, "name")
      name -> Port(name, positive(p, "width"), direction, flag(p, "clock"), reset)
    }
    check(ports.map(_._1).distinct.size == ports.size, "duplicate port in greeting")
    ports.toMap

  private def location(node: JsonNode): Option[Location] =
    Option(node.get("location")).filterNot(_.isNull).map { v =>
      Location(string(v,"uri"), count(v,"byte_start"), count(v,"byte_end"),
        positive(v,"line"), positive(v,"column"))
    }

  private def messages(node: JsonNode): Messages =
    def items(name: String, limit: Int) =
      val list = Option(node.get(name))
      val more = name + "_truncated"
      check(node.has(more) == list.nonEmpty, s"incomplete $name")
      val values = list.fold(Vector.empty[JsonNode])(entries)
      check(values.size <= limit, s"too many $name")
      values -> (list.nonEmpty && flag(node, more))
    val (logs, logsTruncated) = items("logs", 128)
    val (warnings, warningsTruncated) = items("warnings", 64)
    val decoded = warnings.map { w =>
      check(string(w,"code") == "W_SIM_UNIQUE" && w.has("location"), "invalid simulator warning")
      SimWarning(string(w,"code"), string(w,"path"), count(w,"cycle"), string(w,"message"), location(w))
    }
    Messages(logs.map(text), logsTruncated, decoded, warningsTruncated)

  private def failure(node: JsonNode, op: String, step: Long, cycle: Long): SimulationFailure =
    val error = field(node, "error")
    val code = string(error, "code")
    val phase = string(error, "phase")
    val terminal = flag(node, "terminal")
    val attempted = Option(error.get("attempted_cycle")).map(number)
    val path = Option(error.get("path")).map(text)
    val expected = Option(error.get("expected")).map(logic).map(_.bits)
    val actual = Option(error.get("actual")).map(logic).map(_.bits)
    if terminal then
      check(op == "step" && Set("drive", "rising", "falling", "expect")(phase), "invalid terminal phase")
      val valid = code match
        case "mismatch" => phase == "expect" && path.nonEmpty && expected.nonEmpty && actual.nonEmpty
        case "assertion" => attempted.nonEmpty && path.nonEmpty
        case "runtime" => true
        case _ => false
      check(valid, "invalid terminal failure")
    else check(code == "invalid" && phase == "validate", "invalid rejection")
    val m = messages(node)
    SimulationFailure(code, phase, string(error, "message"), terminal, step, cycle,
      attempted, path, expected, actual, location(error),
      m.logs, m.logsTruncated, m.warnings, m.warningsTruncated)

  private def signal(node: JsonNode): SignalInfo =
    val kind = string(node, "kind")
    check(Set("port","signal","register")(kind), "invalid signal kind")
    val source = Option(field(node,"source")).filterNot(_.isNull).map { src =>
      def position(key: String) =
        val p = field(field(src, "range"), key)
        Position(count(p, "line"), count(p, "character"))
      Source(string(src,"uri"), count(src,"byte_start"), count(src,"byte_end"),
        position("start"), position("end"))
    }
    SignalInfo(nonempty(node,"path"), positive(node,"width"), kind, source)

  private def page(req: JsonNode, reply: JsonNode, op: String): SignalPage =
    val signals = entries(field(reply, "signals")).map(signal)
    if op == "describe" then
      check(signals.size == field(req, "paths").size(), "wrong number of descriptions")
      SignalPage(signals, None)
    else
      val next = Option(field(reply, "next_offset")).filterNot(_.isNull).map(number)
      val offset = Option(req.get("offset")).fold(0L)(number)
      check(next.forall(n => n > offset && signals.nonEmpty), "invalid discovery cursor")
      SignalPage(signals, next)

  private def memory(req: JsonNode, reply: JsonNode, top: String): MemoryRead =
    val path = nonempty(reply, "path")
    val canonical = nonempty(reply, "canonical_path")
    val address = count(reply, "address")
    val depth = count(reply, "depth")
    val width = positive(reply, "width")
    val name = string(req, "path")
    check(path.startsWith(top + "."), "memory path outside selected top")
    val relative = path.drop(top.length + 1)
    check(relative.nonEmpty && canonical.endsWith("." + relative) &&
      Set(path, relative, canonical)(name), "unexpected memory path")
    val words = entries(field(reply,"words")).map(logic)
    check(address == count(req,"address") && depth <= 0xffffffffL &&
      depth >= address + words.size && words.size == Option(req.get("count")).fold(1L)(number) &&
      words.forall(_.width == width) && words.size.toLong * width <= 8388608L, "invalid memory sample")
    MemoryRead(path, canonical, width, depth, address, words)

  def decode(req: JsonNode, reply: JsonNode, top: String, steps: Long, cycles: Long): Answer =
    val op = string(req, "op")
    val ok = flag(reply,"ok")
    if ok && (op == "describe" || op == "signals") then
      return Answer.Discovered(page(req, reply, op))
    val step = count(reply,"step")
    val cycle = count(reply,"cycle")
    val terminal = !ok && flag(reply,"terminal")
    if op == "step" && (ok || terminal) then
      val n = Option(req.get("repeat")).fold(1L)(number)
      val delta = step - steps
      check(cycle >= cycles && delta > 0 && delta <= n && (!ok || delta == n), "invalid step counters")
    else check(step == steps && cycle == cycles, "read or rejection changed simulator time")
    if !ok then Answer.Failed(failure(reply, op, step, cycle))
    else if op == "memory" then Answer.ReadMemory(memory(req, reply, top))
    else
      val values = field(reply,"values")
      val names = Option(req.get("read")).fold(Set.empty[String])(n => entries(n).map(text).toSet)
      check(keys(values) == names, "sample does not contain exactly the requested paths")
      val result = Sample(step, cycle, names.iterator.map(k => k -> logic(values.get(k))).toMap)
      Answer.Sampled(result, messages(reply))

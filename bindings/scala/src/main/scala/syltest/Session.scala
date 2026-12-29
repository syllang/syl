package syltest

import java.nio.file.Path
import tools.jackson.databind.JsonNode
import tools.jackson.databind.node.ObjectNode

/** Use the session from one test thread. The child process and optional
  * recording are both finalized by Design.sim, including on a test failure.
  */
final class SimSession private[syltest] (
    channel: Channel,
    private[syltest] val greeting: JsonNode,
    val ports: Map[String, Port],
    recorder: Option[Recorder]
) extends AutoCloseable:
  val top: String = Protocol.string(greeting, "top")
  val sourceSha256: String = Protocol.string(greeting, "source_sha256")
  val memorySha256: String = Protocol.string(greeting, "memory_sha256")
  private var stepCount = 0L
  private var cycleCount = 0L
  private var messages = Messages()
  private var closed = false
  def steps: Long = stepCount
  def cycle: Long = cycleCount
  def logs: Vector[String] = messages.logs
  def logsTruncated: Boolean = messages.logsTruncated
  def warnings: Vector[SimWarning] = messages.warnings
  def warningsTruncated: Boolean = messages.warningsTruncated
  def diagnostics: String = channel.diagnostics

  private def dispose(): Unit =
    closed = true
    try channel.close()
    finally recorder.foreach(_.close())

  private def finish(response: channel.Exchange, terminal: Boolean): Unit =
    response.finish(terminal)
    recorder.foreach(_.finish())
    dispose()

  override def close(): Unit = synchronized {
    if !closed then
      try
        val response = channel.exchange(Json.obj().put("op", "close"))
        val reply = response.reply
        Protocol.check(Protocol.flag(reply, "ok") &&
          !Set("step","cycle","error","values","signals").exists(reply.has), "invalid close reply")
        finish(response, terminal = false)
      finally if !closed then dispose()
  }

  private def exchange(req: JsonNode, expected: Option[JsonNode] = None): Answer = synchronized {
    if closed then throw ProtocolError("simulation session is closed")
    val response = try channel.exchange(req)
    catch
      case e: IllegalArgumentException => throw e // Local size rejection, nothing was sent.
      case e: Throwable =>
        dispose()
        throw e
    try
      val reply = response.reply
      val answer = Protocol.decode(req, reply, top, steps, cycle)
      if expected.exists(_ != reply) then throw ReplayError(s"reply differs at step $steps")
      answer match
        case Answer.Failed(error) if !error.terminal => ()
        case _ => recorder.foreach(_.accepted(req, reply))
      answer match
        case Answer.Sampled(sample, output) =>
          stepCount = sample.step
          cycleCount = sample.cycle
          if Protocol.string(req, "op") == "step" then messages = output
        case Answer.Failed(error) if error.terminal =>
          stepCount = error.step
          cycleCount = error.cycle
          messages = Messages(error.logs, error.logsTruncated, error.warnings, error.warningsTruncated)
          finish(response, terminal = true)
        case _ => ()
      answer
    catch
      case e: Throwable =>
        if !closed then dispose()
        throw e
  }

  private[syltest] def reproduce(request: JsonNode, expected: JsonNode): Option[SimulationFailure] =
    exchange(request, Some(expected)) match
      case Answer.Failed(f) if f.terminal => Some(f)
      case Answer.Failed(_) => throw ReplayError("recorded a rejected request")
      case _ => None

  private def send(req: JsonNode): Answer =
    exchange(req) match
      case Answer.Failed(f) => throw f
      case result => result

  private def names(values: Seq[String]): JsonNode =
    val array = Json.arr()
    values.foreach(v => array.add(v))
    array

  // Only link aliases that resolve to the exact descriptor of a physical
  // drivable pin. Flattening arbitrary dots would also match internal signals.
  private lazy val drivable: Map[SignalInfo, String] =
    val pins = ports.valuesIterator.filter(p => !p.clock && p.direction != "out").map(_.name).toVector
    val linked = pins.grouped(128).flatMap(batch => describeMany(batch).zip(batch)).toMap
    Protocol.check(linked.size == pins.size, "ambiguous top input descriptors")
    linked

  private val aliases = scala.collection.mutable.Map.empty[String, String]
  private def driveName(name: String): String =
    if !name.contains('.') || ports.contains(name) then name
    else aliases.getOrElseUpdate(name, {
      val signal = describe(name)
      // Keep unlinked names intact for normal compiler validation and diagnostics.
      if signal.kind == "port" then drivable.getOrElse(signal, name) else name
    })

  private def words(values: Map[String, DriveValue], drive: Boolean = false): JsonNode =
    val obj = Json.obj()
    values.foreach { (name, value) =>
      val key = if drive then driveName(name) else name
      require(!obj.has(key), s"duplicate drive for $key")
      obj.put(key, LogicValue.encode(value))
    }
    obj

  private def sample(req: ObjectNode): Sample = send(req) match
    case Answer.Sampled(result, _) => result
    case _ => throw ProtocolError("expected a sample")

  private def unique(names: Iterable[String], role: String): String =
    names.toList match
      case List(name) => name
      case _ => throw IllegalArgumentException(s"select a $role explicitly")

  private def clockGroup(clocks: Seq[String]): Seq[String] =
    if clocks.nonEmpty then clocks
    else Seq(unique(ports.values.filter(_.clock).map(_.name), "clock"))

  def /(name: String): SignalHandle = SignalHandle(this, name)

  /** Atomic drives, optional grouped pulses and one settled final sample. */
  def transaction(
      drive: Map[String, DriveValue] = Map.empty,
      clocks: Seq[String] = Seq.empty,
      read: Seq[String] = Seq.empty,
      expect: Map[String, DriveValue] = Map.empty,
      repeat: Int = 1
  ): Sample =
    sample(Json.obj().put("op", "step").put("repeat", repeat)
      .set("drive", words(drive, drive = true)).set("clocks", names(clocks))
      .set("read", names(read)).set("expect", words(expect)))

  /** Pulse the unique clock by default. Pass the clocks explicitly for multiple domains. */
  def step(
      n: Int = 1, drive: Map[String, DriveValue] = Map.empty,
      read: Seq[String] = Seq.empty, expect: Map[String, DriveValue] = Map.empty,
      clocks: Seq[String] = Seq.empty
  ): Sample = transaction(drive, clockGroup(clocks), read, expect, n)

  def poke(path: String, value: DriveValue): Unit =
    transaction(drive = Map(path -> value))

  def expect(path: String, value: DriveValue): Unit =
    transaction(expect = Map(path -> value))

  def read(paths: String*): Sample =
    if steps == 0 then transaction(read = paths)
    else sample(Json.obj().put("op", "peek").set("read", names(paths)))

  def peek(path: String): LogicValue = read(path)(path)

  /** Assert, pulse and release with no extra clock. Zero cycles selects an
    * asynchronous assert and release using two clock-free settles.
    */
  def reset(cycles: Int = 1, signal: String = "", clocks: Seq[String] = Seq.empty,
            drive: Map[String, DriveValue] = Map.empty): Unit =
    require(cycles >= 0 && cycles <= 100000, "invalid reset duration")
    val resets = ports.values.filter(_.reset.nonEmpty).map(_.name)
    val name = if signal.isEmpty then unique(resets,"reset") else signal
    val high = ports.get(name).flatMap(_.reset).getOrElse(
      throw IllegalArgumentException(s"not a reset port: $name")) == "high"
    require(!drive.contains(name), s"conflicting drive of reset $name")
    val asserted = drive.updated(name, high)
    if cycles == 0 then
      require(clocks.isEmpty, "an asynchronous pulse uses no clocks")
      transaction(drive = asserted)
    else step(cycles, drive = asserted, clocks = clocks)
    poke(name, !high)

  /** Check now, then after each pulse. A timeout leaves this session usable. */
  def waitUntil(maxPulses: Int, clocks: Seq[String] = Seq.empty)(ready: SimSession => Boolean): Int =
    require(maxPulses >= 0, "negative wait limit")
    var elapsed = 0
    while !ready(this) do
      if elapsed == maxPulses then throw WaitTimeout(elapsed)
      step(clocks = clocks)
      elapsed += 1
    elapsed

  private def discover(req: JsonNode): SignalPage = send(req) match
    case Answer.Discovered(page) => page
    case _ => throw ProtocolError("expected a signal description")

  def describe(path: String): SignalInfo = describeMany(Seq(path)).head
  def describeMany(paths: Seq[String]): Vector[SignalInfo] =
    discover(Json.obj().put("op","describe").set("paths", names(paths))).signals

  def signalPage(prefix: String = "", offset: Long = 0, limit: Int = 128): SignalPage =
    discover(Json.obj().put("op","signals").put("prefix",prefix).put("offset",offset).put("limit",limit))

  def signals(prefix: String = "", pageSize: Int = 128): Vector[SignalInfo] =
    val result = Vector.newBuilder[SignalInfo]
    var offset = Option(0L)
    while offset.nonEmpty do
      val page = signalPage(prefix, offset.get, pageSize)
      result ++= page.signals
      offset = page.nextOffset
    result.result()

  /** Read the current words directly, including at step zero before the first settle. */
  def readMemory(path: String, address: Long, count: Int): MemoryRead =
    require(path.nonEmpty && address >= 0 && address <= 0xffffffffL && count >= 1 && count <= 256,
      "expected a memory path, unsigned word address and 1..256 words")
    send(Json.obj().put("op","memory").put("path",path).put("address",address).put("count",count)) match
      case Answer.ReadMemory(result) => result
      case _ => throw ProtocolError("expected memory data")

  def memory(path: String, address: Long): LogicValue = readMemory(path, address, 1).head

final class SignalHandle private[syltest] (session: SimSession, val path: String):
  def /(child: String): SignalHandle = SignalHandle(session, s"$path.$child")
  def describe(): SignalInfo = session.describe(path)
  def peek(): LogicValue = session.peek(path)
  def poke(value: DriveValue): Unit = session.poke(path, value)
  def expect(value: DriveValue): Unit = session.expect(path, value)

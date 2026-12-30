package syltest

import java.nio.file.Path

type Parameter = Int | Long | BigInt | Boolean

/** A caller-selected design. Project paths are relative to cwd, independently
  * of where a session is recorded. No command line is read from a recording.
  */
final case class Design(
    input: String = "",
    top: String = "",
    params: Map[String, Parameter] = Map.empty,
    instance: Option[String] = None,
    cwd: Path = Path.of("."),
    executable: String = sys.env.getOrElse("SYLC", "sylc"),
    manifest: Option[String] = None,
    stdRoot: Option[String] = None,
    noStd: Boolean = false,
    packageRoot: Option[String] = None,
    resources: Map[String, String] = Map.empty,
    memInits: Map[String, String] = Map.empty,
    strictUnique: Boolean = false,
    failOnX: Boolean = false,
    timeoutMs: Long = 30000L
):
  require(top.nonEmpty != instance.nonEmpty, "select exactly one top or saved instance")
  require(instance.isEmpty || params.isEmpty, "saved instances already specify parameters")
  require(timeoutMs > 0, "timeoutMs must be positive")

  private[syltest] def command(op: String): Vector[String] =
    val args = Vector.newBuilder[String]
    args ++= Seq(executable, op)
    if input.nonEmpty then args += input
    instance match
      case Some(path) => args ++= Seq("--instance", path)
      case None =>
        args ++= Seq("--top", top)
        for (name, value) <- params.toSeq.sortBy(_._1) do
          require(name.nonEmpty && !name.contains('='), "invalid parameter name")
          value match
            case _: Boolean => ()
            case number =>
              val nat = BigInt(number.toString)
              require(nat >= 0 && nat.bitLength <= 64, s"invalid unsigned parameter $name")
          args ++= Seq("--param", s"$name=$value")
    manifest.foreach(path => args ++= Seq("--manifest", path))
    stdRoot.foreach(path => args ++= Seq("--std-root", path))
    packageRoot.foreach(path => args ++= Seq("--package-root", path))
    if noStd then args += "--no-std"
    for (name, path) <- resources.toSeq.sortBy(_._1) do
      args ++= Seq("--resource", s"$name=$path")
    args.result()

  private[syltest] def simulationCommand: Vector[String] =
    command("sim") ++ Vector("--interactive") ++
      Option.when(strictUnique)("--strict-unique") ++
      Option.when(failOnX)("--fail-on-x") ++
      memInits.toVector.sortBy(_._1).flatMap { (name, file) =>
        Vector("--mem-init", s"$name=$file")
      }

  /** Manual lifecycle for test frameworks. Call close to check process exit. */
  def open(record: Option[Path] = None): SimSession =
    val channel = Channel.start(this)
    try
      val ready = channel.greeting()
      val ports = Protocol.greeting(ready, this)
      SimSession(channel, ready, ports, record.map(path => Recorder.create(path, ready)))
    catch
      case e: Throwable =>
        channel.close()
        throw e

  /** Scope a fresh process to one test and preserve the first failure. */
  def sim[A](record: Option[Path] = None)(test: SimSession => A): A =
    scala.util.Using.resource(open(record))(test)

  /** Verify all recorded interactions in a fresh process on this design. */
  def replaySession(path: Path): ReplayReport = Replay.verify(this, path)

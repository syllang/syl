package syltest

import java.nio.file.Path
import tools.jackson.databind.JsonNode
import tools.jackson.databind.node.NullNode

/** Closed symbolic expressions for the compiler's versioned property language. */
object Formal:
  private[syltest] def requireSourceModel(design: Design): Unit =
    require(design.memInits.isEmpty,
      "formal checks and witness replay cannot use simulation memInits. " +
      "Use an inline Syl initializer or explicitly select design.copy(memInits = Map.empty)")

  final class Expr private[Formal] (
      private[Formal] val node: JsonNode,
      private[Formal] val depth: Int = 1,
      private[Formal] val nodes: Int = 1,
      private val history: Boolean = false
  ):
    // Bound the expanded tree before serializing a DAG with shared subexpressions.
    require(depth <= 32 && nodes <= 1024, "expression exceeds depth 32 or 1024 nodes")
    private def binary(op: String, rhs: Expr): Expr =
      new Expr(Json.obj().set(op, Json.arr().add(node).add(rhs.node)),
        1 + depth.max(rhs.depth), 1 + nodes + rhs.nodes, history || rhs.history)
    def ===(rhs: Expr): Expr = binary("eq", rhs)
    def =/=(rhs: Expr): Expr = binary("neq", rhs)
    def &&(rhs: Expr): Expr = binary("and", rhs)
    def ||(rhs: Expr): Expr = binary("or", rhs)
    def implies(rhs: Expr): Expr = binary("implies", rhs)
    def unary_! : Expr = new Expr(Json.obj().set("not", node), depth + 1, nodes + 1, history)
    def past: Expr =
      require(!history, "nested past is unsupported")
      new Expr(Json.obj().set("past", node), depth + 1, nodes + 1, true)

  def port(name: String): Expr =
    require(name.length <= 65536 && name.matches("[A-Za-z_][A-Za-z0-9_]*"), "expected a physical top port")
    new Expr(Json.obj().put("port", name))

  def bits(digits: String): Expr =
    require(digits.matches("[01]{1,4096}"), "expected 1 to 4096 binary digits")
    new Expr(Json.obj().put("bits", digits))

  def bits(value: BigInt, width: Int): Expr =
    require(value >= 0 && width >= 1 && width <= 4096 && value.bitLength <= width,
      "unsigned constant does not fit its width")
    val digits = value.toString(2)
    bits("0" * (width - digits.length) + digits)

  final class Property private[Formal] (
      val name: String, val kind: String, private[Formal] val expr: Expr,
      private[Formal] val enable: Option[Expr] = None
  ):
    require(name.matches("[A-Za-z_][A-Za-z0-9_]{0,63}"), "invalid property name")
    def when(condition: Expr): Property =
      require(enable.isEmpty, "combine enable conditions with &&")
      new Property(name, kind, expr, Some(condition))

  def check(name: String, expr: Expr): Property = new Property(name, "assert", expr)
  def assume(name: String, expr: Expr): Property = new Property(name, "assume", expr)
  def cover(name: String, expr: Expr): Property = new Property(name, "cover", expr)

  private[syltest] def document(props: Seq[Property]): Option[JsonNode] =
    if props.isEmpty then return None
    require(props.size <= 64 && props.map(_.name).distinct.size == props.size,
      "expected at most 64 uniquely named properties")
    val doc = Json.obj().put("schema_version", 1)
    val entries = doc.putArray("properties")
    var nodes = 0
    props.foreach { p =>
      nodes += p.expr.nodes + p.enable.fold(0)(_.nodes)
      require(nodes <= 1024, "property set exceeds 1024 nodes")
      val row = Json.obj().put("name", p.name).put("kind", p.kind).set("expr", p.expr.node)
      p.enable.foreach(e => row.set("enable", e.node))
      entries.add(row)
    }
    // Names and constants have been restricted to ASCII.
    require(Json.render(doc).length <= 65536, "property document exceeds 64 KiB")
    Some(doc)

import Formal.Property

/** Each call launches a fresh solver job. Use a new outDir for each call. */
final case class FormalJob(
    design: Design,
    depth: Int = 16,
    solver: String = "yices",
    timeout: Int = 60,
    resetCycles: Option[Int] = None,
    assumeStreams: Seq[String] = Seq.empty,
    outDir: Option[Path] = None
):
  Formal.requireSourceModel(design)
  require(depth > 0 && timeout > 0 && resetCycles.forall(n => n >= 0 && n < depth),
    "expected positive timeout and at least one post-reset edge")
  require(Set("z3", "yices").contains(solver), "solver must be z3 or yices")
  require(assumeStreams.distinct.size == assumeStreams.size, "duplicate stream assumption")

  def prove(props: Property*): FormalResult = run("prove", props)
  def bmc(props: Property*): FormalResult = run("bmc", props)
  def cover(props: Property*): FormalResult = run("cover", props)
  def coverOutput(port: String, props: Property*): FormalResult =
    run("cover", props, Vector("--goal", port))
  def coverStream(stream: String, props: Property*): FormalResult =
    run("cover", props, Vector("--cover-stream", stream))

  private def run(mode: String, props: Seq[Property], target: Vector[String] = Vector.empty): FormalResult =
    val doc = Formal.document(props)
    val covers = props.filter(_.kind == "cover")
    val count = covers.size + (if target.isEmpty then 0 else 1)
    require(count == (if mode == "cover" then 1 else 0), "choose exactly one target for cover jobs only")
    val goal = target.headOption match
      case Some("--goal") => Json.obj().put("kind", "output_high").put("port", target.last)
      case Some(_) => Json.obj().put("kind", "stall_then_transfer").put("stream", target.last)
      case None if covers.nonEmpty => Json.obj().put("kind", "property").put("name", covers.head.name)
      case None => NullNode.getInstance()
    val args = design.command(if mode == "bmc" then "prove" else mode) ++
      Vector("--json", "--depth", depth.toString, "--solver", solver, "--timeout", timeout.toString) ++
      Option.when(mode == "bmc")("--bmc") ++ target ++
      resetCycles.toSeq.flatMap(n => Seq("--reset-cycles", n.toString)) ++
      assumeStreams.flatMap(s => Seq("--assume-stream", s)) ++
      outDir.toSeq.flatMap(p => Seq("--out-dir", p.toString))
    val response = FormalCli.invoke(design, args, timeout * 1000L + 30000L, doc)
    response.job(this, mode, goal, doc)

extension (design: Design)
  def formal(
      depth: Int = 16,
      solver: String = "yices",
      timeout: Int = 60,
      resetCycles: Option[Int] = None,
      assumeStreams: Seq[String] = Seq.empty,
      outDir: Option[Path] = None
  ): FormalJob = FormalJob(design, depth, solver, timeout, resetCycles, assumeStreams, outDir)

  def prove(props: Property*): FormalResult = design.formal().prove(props*)
  def bmc(props: Property*): FormalResult = design.formal().bmc(props*)
  def cover(props: Property*): FormalResult = design.formal().cover(props*)

  def replay(witness: Path, vcd: Option[Path] = None, stimulusOut: Option[Path] = None): FormalResult =
    Formal.requireSourceModel(design)
    val args = design.command("replay") ++ Vector("--json", "--witness", witness.toString) ++
      vcd.toSeq.flatMap(p => Seq("--vcd", p.toString)) ++
      stimulusOut.toSeq.flatMap(p => Seq("--stimulus-out", p.toString))
    FormalCli.invoke(design, args, design.timeoutMs, None).replay(design, witness)

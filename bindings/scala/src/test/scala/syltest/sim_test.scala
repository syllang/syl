package syltest

import java.nio.file.{Files, Path}
import scala.collection.mutable
import scala.jdk.CollectionConverters.*
import scala.util.Using

private[syltest] object LiveFixtures:
  val root = Path.of("../..").toAbsolutePath.normalize()
  val skid = Design("examples/formal/checked_skid.syl", "CheckedSkid", cwd = root)
  val fifo = Design("examples/std/fifo.syl", "SyncFifo",
    params = Map("T_WIDTH" -> 8, "DEPTH" -> 4), cwd = root)
  def local(top: String): Design = Design("src/test/resources/sim_test.syl", top)
  val idle = Map("up_valid" -> 0, "up_payload" -> 0, "down_ready" -> 0)

  def temporary(body: Path => Unit): Unit =
    val dir = Files.createTempDirectory("syltest work ")
    try body(dir)
    finally
      Using.resource(Files.walk(dir)) { paths =>
        paths.iterator().asScala.toVector.reverse.foreach(p => Files.deleteIfExists(p))
      }

class RealSimTests extends munit.FunSuite:
  import LiveFixtures.*

  test("discover a child register, sample before a pulse and check the settled transaction") {
    skid.sim() { dut =>
      assertEquals(dut.top, "CheckedSkid")
      assertEquals(dut.ports("up_payload").width, 8)
      val head = dut / "buffered" / "head"
      val desc = head.describe()
      assertEquals(desc.path, "CheckedSkid.buffered.head")
      assertEquals(desc.kind, "register")
      assertEquals(desc.width, 8)
      assert(desc.source.get.uri.contains("std/skid.syl"))
      val all = dut.signals("buffered.", pageSize = 2)
      assert(all.contains(desc))
      assert(all.exists(_.path == "CheckedSkid.buffered.full"))
      assertEquals(dut.describeMany(Seq("buffered.head","down_payload")).head, desc)
      assertEquals(dut.steps, 0L)
      dut.reset(drive = idle)
      dut.step(drive = Map("up_valid" -> true, "up_payload" -> 17))
      val pre = dut.transaction(drive = Map("up_payload" -> 34),
        read = Seq("buffered.full","buffered.push"))
      assert(!pre("buffered.full").toBoolean)
      assert(pre("buffered.push").toBoolean)
      val post = dut.transaction(clocks = Seq("clk"), read = Seq("buffered.tail"),
        expect = Map("buffered.full" -> true, "down_payload" -> 17))
      assertEquals(post("buffered.tail").toInt, 34)
      assertEquals(head.peek().bits,"00010001")
      assertEquals(dut.steps, post.step)
      assertEquals(dut.cycle, 3L)
      head.expect(17)
      dut.transaction(drive = Map("up_valid" -> 0, "down_ready" -> 1))
      assertEquals(dut.waitUntil(2)(d => !d.peek("down_valid").toBoolean), 2)
      intercept[WaitTimeout](dut.waitUntil(1)(_.peek("down_valid").toBoolean))
      assertEquals(dut.waitUntil(0)(_.peek("up_ready").toBoolean), 0)
    }
  }

  test("adaptive stalls deliver a deterministic queue in order") {
    skid.sim() { dut =>
      dut.reset(drive = idle)
      val expected = mutable.Queue.empty[Int]
      val random = scala.util.Random(29L)
      var sent = 0
      var received = 0
      var ticks = 0
      while received < 64 && ticks < 512 do
        val valid = sent < 64
        val ready = random.nextInt(3) == 0
        val state = dut.transaction(
          drive = Map("up_payload" -> sent, "up_valid" -> valid, "down_ready" -> ready),
          read = Seq("up_ready", "down_valid", "down_payload", "buffered.full"))
        assertEquals(state("buffered.full").toBoolean, expected.size == 2)
        assertEquals(state("down_valid").toBoolean, expected.nonEmpty)
        if ready && expected.nonEmpty then
          assertEquals(state("down_payload").toInt, expected.dequeue())
          received += 1
        if valid && state("up_ready").toBoolean then
          expected.enqueue(sent)
          sent += 1
        dut.step()
        ticks += 1
      assertEquals((sent,received), (64,64))
      assert(expected.isEmpty)
    }
  }

  test("active-low reset, 257-bit words and literal X/Z samples") {
    local("Register").sim() { dut =>
      dut.reset(cycles = 2, drive = Map("data" -> 1))
      assertEquals(dut.cycle, 2L)
      assert(dut.peek("rst_n").toBoolean)
      dut.expect("q", 0)
      val wide = (BigInt(1) << 256) + 123
      val sample = dut.step(drive = Map("data" -> wide), read = Seq("q"))
      assertEquals(sample("q").toBigInt, wide)
      intercept[ArithmeticException](sample("q").toLong)
      val bits = "xz" + "1" * 255
      val word = dut.step(drive = Map("data" -> bits), expect = Map("q" -> bits), read = Seq("q"))("q")
      assert(word.hasUnknown)
      assertEquals(word.bits, bits)
      assertEquals(word.toBigIntOption, None)
      intercept[ArithmeticException](word.toBigInt)
      intercept[IllegalArgumentException](LogicValue("01").toBoolean)
      intercept[IllegalArgumentException](dut.poke("data", -1))
      intercept[IllegalArgumentException](dut.poke("data", "0b01"))
    }
  }

  test("asynchronous reset settles without an edge") {
    Design("examples/std/cdc.syl", "Sync2FFAsyncLow", cwd = root).sim() { dut =>
      dut.reset(cycles = 0, drive = Map("async_in" -> 1))
      dut.expect("sync_out", 0)
      assertEquals(dut.cycle, 0L)
      dut.step(2, expect = Map("sync_out" -> 1))
      dut.reset(cycles = 0)
      assertEquals(dut.peek("sync_out").bits, "0")
      assertEquals(dut.cycle, 2L)
    }
  }

  test("multi-clock designs require a group and wait only on selected clocks") {
    Design("examples/std/cdc.syl", "PulseSynchronizer", cwd = root).sim() { dut =>
      intercept[IllegalArgumentException](dut.step())
      intercept[IllegalArgumentException](dut.reset())
      assertEquals(dut.steps, 0L)
      dut.reset(signal = "src_rst", clocks = Seq("src_clk","dst_clk"),
        drive = Map("dst_rst" -> 1, "src_pulse" -> 0))
      dut.step(clocks = Seq("src_clk"), drive = Map("src_pulse" -> 1, "dst_rst" -> 0))
      assertEquals(dut.waitUntil(3, Seq("dst_clk"))(_.peek("dst_pulse").toBoolean), 2)
      assertEquals(dut.cycle, 4L)
    }
  }

  test("reject invalid transactions without partially applying a drive") {
    skid.sim() { dut =>
      dut.reset(drive = idle)
      val time = (dut.steps, dut.cycle)
      for action <- List[() => Any](
        () => dut.transaction(drive = Map("up_valid" -> 1, "buffered.head" -> 8)),
        () => dut.step(drive = Map("up_valid" -> 1, "up_payload" -> "xz")),
        () => dut.transaction(drive = Map("up_valid" -> 1), read = Seq("head")),
        () => dut.transaction(drive = Map("up_valid" -> 1), clocks = Seq("clk","clk")),
        () => dut.poke("clk",1),
        () => dut.poke("down_valid",1),
        () => dut.poke("up_payload",256)
      ) do
        val e = intercept[SimulationFailure](action())
        assertEquals(e.code, "invalid")
        assert(!e.terminal)
        assertEquals((dut.steps, dut.cycle), time)
        assertEquals(dut.peek("up_valid").bits, "0")
      dut.step(drive = Map("up_valid" -> 1, "up_payload" -> 17), expect = Map("buffered.head" -> 17))
    }
  }

  test("upper-case X and Z normalize before drives, expectations and comparisons") {
    assertEquals(LogicValue("XxZz").bits, "xxzz")
    local("Echo").sim() { dut =>
      dut.poke("data", "01XZ")
      dut.expect("value", "01xZ")
      assertEquals(dut.peek("value"), LogicValue("01xz"))
      assertEquals(dut.peek("value").toBigIntOption, None)
    }
  }

  test("clock-free DUT and first peek settle exactly once") {
    local("Echo").sim() { dut =>
      assert(dut.peek("value").hasUnknown)
      assertEquals(dut.steps,1L)
      dut.poke("data", "0xz1")
      assertEquals(dut.peek("value").bits,"0xz1")
      assertEquals(dut.steps,2L)
      assertEquals(dut.cycle,0L)
      intercept[IllegalArgumentException](dut.step())
    }
  }

  test("read memory through relative, selected and canonical names without advancing time") {
    fifo.sim() { dut =>
      dut.step(drive = Map("rst" -> 1, "push" -> 0, "pop" -> 0, "wdata" -> 0))
      assertEquals(dut.memory("storage",0).bits,"xxxxxxxx")
      dut.step(drive = Map("rst" -> 0, "push" -> 1, "wdata" -> 17))
      val words = dut.readMemory("storage",0,4)
      assertEquals(words.map(_.bits).toList, List("00010001","xxxxxxxx","xxxxxxxx","xxxxxxxx"))
      assertEquals(words.path,"SyncFifo.storage")
      assertEquals(words.canonicalPath,"std.fifo.SyncFifo.storage")
      assertEquals((words.width, words.depth), (8,4L))
      assertEquals(dut.memory(words.path,0).toInt,17)
      assertEquals(dut.memory(words.canonicalPath,0).toInt,17)
      intercept[SimulationFailure](dut.readMemory("storage", 3, 2))
      intercept[IllegalArgumentException](dut.readMemory("storage", 0, 257))
      assertEquals((dut.steps,dut.cycle),(2L,2L))
    }
  }

  test("DUT logs and unique warnings are bounded and preserved on failure") {
    local("Logger").sim() { dut =>
      dut.step(130)
      assertEquals(dut.logs.size,128)
      assert(dut.logsTruncated)
      dut.step()
      assertEquals(dut.logs.size,1)
      assert(!dut.logsTruncated)
    }
    local("Overlap").sim() { dut =>
      dut.step(65, drive = Map("i" -> true))
      assert(dut.warningsTruncated)
      assertEquals(dut.warnings.size,64)
      assertEquals(dut.warnings.head.code,"W_SIM_UNIQUE")
      dut.poke("i",0)
      assert(dut.warnings.isEmpty && !dut.warningsTruncated)
      val e = intercept[SimulationFailure](dut.transaction(drive = Map("i" -> 1), expect = Map("y" -> 0)))
      assertEquals(e.code,"mismatch")
      assert(e.terminal && e.warnings.nonEmpty)
      intercept[ProtocolError](dut.peek("y"))
    }
    val e = intercept[SimulationFailure] {
      local("Overlap").copy(strictUnique = true).sim()(_.poke("i",1))
    }
    assertEquals(e.code,"runtime")
  }

  test("startup diagnostics and failed assertion report the original edge") {
    val bad = intercept[ProcessError](skid.copy(top = "Missing").sim()(_ => ()))
    assert(bad.diagnostics.contains("Missing"),bad.diagnostics)
    val probe = Design("examples/verification/backpressure_test.syl", "BackpressureProbe",
      params = Map("INJECT" -> true), cwd = root)
    val e = intercept[SimulationFailure] {
      probe.sim() { dut =>
        dut.step(drive = Map("rst" -> 1, "active" -> 0, "ready" -> 0))
        dut.step(6, drive = Map("rst" -> 0, "active" -> 1))
      }
    }
    assertEquals(e.code,"assertion")
    assertEquals(e.phase,"rising")
    assertEquals(e.path,Some("BackpressureProbe.assert[0]"))
    assertEquals((e.step,e.cycle,e.attemptedCycle),(3L,2L,Some(3L)))
    assertEquals(e.location.map(_.line), Some(26))
  }

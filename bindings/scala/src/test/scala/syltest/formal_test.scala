package syltest

import java.nio.file.{Files, Path}
import scala.jdk.CollectionConverters.*
import scala.util.Using
import tools.jackson.databind.node.{NullNode, ObjectNode}

import Formal.{bits, check, port}
import FormalStatus.*

private def withFormalDir(body: Path => Unit): Unit =
  val root = Files.createTempDirectory("syltest-formal-test-")
  try body(root)
  finally
    Using.resource(Files.walk(root)) { paths =>
      paths.iterator.asScala.toVector.reverse.foreach(p => Files.deleteIfExists(p))
    }

class FormalProtocolTests extends munit.FunSuite:
  test("named expressions have a bounded expansion and no raw HDL") {
    val a = port("a")
    val rule = check("rule", (a && (!a || bits("0"))).implies(a =/= a.past)).when(a)
    val doc = Formal.document(Seq(rule)).get
    assertEquals(doc.path("properties").path(0).path("enable").toString, """{"port":"a"}""")
    assertEquals(Formal.document(Seq.empty), None)
    intercept[IllegalArgumentException](bits("0xz"))
    intercept[IllegalArgumentException](bits(8, 3))
    intercept[IllegalArgumentException](port("a || b"))
    intercept[IllegalArgumentException](check("bad.name", a))
    intercept[IllegalArgumentException](Formal.document(Seq(rule, rule)))
    intercept[IllegalArgumentException](a.past.past)
    intercept[IllegalArgumentException]((0 until 10).foldLeft(a)((v, _) => v && v))
    intercept[IllegalArgumentException]((0 until 32).foldLeft(a)((v, _) => !v))
    val job = Design(top = "Top").formal()
    intercept[IllegalArgumentException](job.cover())
    intercept[IllegalArgumentException](job.prove(Formal.cover("one", a)))
    intercept[IllegalArgumentException](job.coverOutput("q", Formal.cover("one", a)))
  }

  test("simulation overlays cannot silently change any formal target") {
    val design = Design(top = "Top", memInits = Map("storage" -> "rom_test.hex"),
      executable = "missing_sylc_test")
    val goal = Formal.cover("hit", port("valid"))
    intercept[IllegalArgumentException](design.prove())
    intercept[IllegalArgumentException](design.bmc())
    intercept[IllegalArgumentException](design.cover(goal))
    intercept[IllegalArgumentException](design.replay(Path.of("witness_test.json")))
    intercept[IllegalArgumentException](FormalJob(design).coverOutput("valid"))
    intercept[IllegalArgumentException](FormalJob(design).coverStream("down"))
  }

  test("changed jobs and inconsistent exit codes cannot pass as proofs") {
    withFormalDir { dir =>
      val design = Design(top = "Top", cwd = dir, params = Map("N" -> BigInt("9007199254740993")))
      val job = design.formal(depth = 5, solver = "z3", outDir = Some(Path.of("proof")))
      val raw = Json.parse("""{
        "schema_version":1,"status":"proved","mode":"prove","top":"Top","out_dir":"proof",
        "engine":"smtbmc","solver_depth":6,"solver":"z3","timeout_seconds":60,"depth":5,
        "message":"ok","parameters":{"N":9007199254740993},
        "environment":{"clock":"clk","synchronous_reset":null,"hold_valid_and_payload_after_stall":[]},
        "assertions":["Top.assert[0]"],"goal":null
      }""").asInstanceOf[ObjectNode]
      def parse(code: Int = 0, props: Option[tools.jackson.databind.JsonNode] = None): FormalResult =
        val saved = raw.deepCopy()
        saved.remove("out_dir")
        Files.createDirectories(dir.resolve("proof"))
        Files.writeString(dir.resolve("proof/result.json"), Json.render(saved))
        FormalResponse(raw, code, "diagnostic").job(job, "prove", NullNode.getInstance(), props)
      parse().expect(Proved)
      Files.writeString(dir.resolve("proof/result.json"), "{}")
      intercept[FormalException](FormalResponse(raw, 0, "").job(job, "prove", NullNode.getInstance(), None))
      intercept[FormalException](parse(1))
      intercept[FormalException](parse(props = Formal.document(Seq(check("p", port("a"))))))
      for (key, changed) <- Seq("depth" -> "6", "solver" -> "\"yices\"", "status" -> "\"bounded\"",
          "schema_version" -> "true", "top" -> "\"Else\"", "timeout_seconds" -> "1",
          "goal" -> "{}", "assertions" -> "[]", "assertions" -> """["property.unrequested"]""",
          "assertions" -> """["Top.assert[0]","Top.assert[0]"]""", "parameters" -> """{"N":9007199254740992}""",
          "parameters" -> """{"N":true}""", "out_dir" -> "\"other\"") do
        val previous = raw.path(key)
        raw.set(key, Json.parse(changed))
        intercept[FormalException](parse())
        raw.set(key, previous)
      for status <- Seq(MissingTool, Timeout, Unknown, Error) do
        raw.put("status", status.wire)
        val result = parse(1).expect(status)
        assertEquals(result.diagnostics, "diagnostic")
        assertEquals(result.counterexample, None)
        intercept[FormalException](result.replay())
        intercept[AssertionError](result.expect(Failed))
    }
  }

  test("replay refuses a different first failure or a spurious exit code") {
    withFormalDir { dir =>
      val design = Design(top = "Top", cwd = dir)
      val path = dir.resolve("counterexample_test.json")
      val raw = Json.parse("""{
        "schema_version":1,"status":"reproduced","mode":"replay","top":"Top","stimulus_steps":2,
        "failure":{"cycle":2,"path":"Top.assert[0]","message":"bad","module":"Top","byte_start":1,"byte_end":3}
      }""").asInstanceOf[ObjectNode]
      val saved = Json.obj().put("schema_version", 1).put("top", "Top")
        .set("parameters", Json.obj()).set("expected", raw.path("failure"))
      Files.writeString(path, Json.render(saved))
      val response = FormalResponse(raw, 0, "")
      response.replay(design, path).expect(Reproduced)
      intercept[FormalException](response.copy(code = 1).replay(design, path))
      raw.path("failure").asInstanceOf[ObjectNode].put("path", "Top.assert[1]")
      intercept[FormalException](response.replay(design, path))
    }
  }

class RealFormalTests extends munit.FunSuite:
  private val examples = Path.of("../../examples").toAbsolutePath.normalize()
  private def delay(dir: Path) = Design(examples.resolve("std/pipeline.syl").toString,
    "DelayStage", Map("T_WIDTH" -> 8), cwd = dir)
  private val capture = check("capture", port("delayed") === port("payload").past)
    .when(!port("stall").past)

  if sys.env.get("SYL_REQUIRE_FORMAL").contains("1") then
    test("named proof, bounded safety, enabled cover and unreachable goal with Z3") {
      withFormalDir { dir =>
        val design = delay(dir)
        val job = design.formal(depth = 8, solver = "z3", resetCycles = Some(2))
        val proof = job.copy(outDir = Some(Path.of("proof"))).prove(capture).expect(Proved)
        assertEquals(proof.outDir, Some(dir.resolve("proof")))
        assert(Files.isRegularFile(dir.resolve("proof/properties.json")))
        val bounded = job.bmc(capture).expect(Bounded)
        intercept[AssertionError](bounded.expect(Proved))
        val go = Formal.assume("flow", !port("stall"))
        val reach = Formal.cover("reach", port("delayed") === bits(17, 8)).when(port("valid"))
        job.cover(capture, go, reach).expect(Covered)
        job.coverOutput("valid", go).expect(Covered)
        val held = Formal.assume("held", port("stall"))
        job.cover(held, Formal.cover("never", port("valid"))).expect(Unreached)
        val err = intercept[FormalException](job.prove(capture, Formal.assume("bad", port("valid"))))
        assert(err.diagnostics.contains("only inputs"), err.toString)
      }
    }

    test("a genuine counterexample has a portable failure identity and a native waveform") {
      withFormalDir { dir =>
        val design = delay(dir)
        val wrong = check("wrong", port("delayed") === port("payload"))
        val failed = design.formal(depth = 8, solver = "z3").bmc(wrong).expect(Failed)
        assertEquals(failed.exitCode, 1)
        assertEquals(failed.nativeStatus, Some("reproduced"))
        assertEquals(failed.failure.get.path, "property.wrong")
        assertEquals(failed.failure.get.cycle, 2L)
        assert(failed.diagnostics.contains("E_FORMAL_ASSERTION"))
        val replay = failed.replay(Some(Path.of("wave_test.vcd")), Some(Path.of("drive_test.json")))
          .expect(Reproduced)
        assertEquals(replay.failure, failed.failure)
        assert(Files.isRegularFile(dir.resolve("wave_test.vcd")))
        assert(Files.isRegularFile(dir.resolve("drive_test.json")))
        val witness = failed.counterexample.get
        val saved = Json.parse(Files.readString(witness))
        saved.path("expected").asInstanceOf[ObjectNode].put("path", "property.elsewhere")
        Files.writeString(witness, Json.render(saved))
        failed.replay().expect(Mismatch)
        saved.path("properties").path("properties").path(0).asInstanceOf[ObjectNode].put("name", "new")
        Files.writeString(witness, Json.render(saved))
        design.replay(witness).expect(Invalid)
      }
    }

    test("wide constants and boolean conditions use the original property document") {
      withFormalDir { dir =>
        val design = delay(dir).copy(params = Map("T_WIDTH" -> 65))
        val d = port("payload")
        val q = port("delayed")
        val word = bits((BigInt(1) << 64) + 1, 65)
        val fixed = Formal.assume("fixed", d === word)
        val rule = check("kept", ((d === word) && (d.past === word)).implies(!(q =/= word) || bits("0")))
          .when(!port("stall").past)
        design.formal(depth = 6, solver = "z3").bmc(fixed, rule).expect(Bounded)
      }
    }

    test("existing Stream assumptions and saved instances use the same target selection") {
      withFormalDir { dir =>
        val skid = Design(examples.resolve("formal/checked_skid.syl").toString, "CheckedSkid", cwd = dir)
        val streams = skid.formal(depth = 8, solver = "z3", assumeStreams = Seq("up"))
        streams.prove().expect(Proved)
        streams.coverStream("down").expect(Covered)
        val design = delay(dir)
        val cmd = design.command("instance") ++ Vector("--out", "instance_test.json")
        assertEquals(new ProcessBuilder(cmd.asJava).directory(dir.toFile).inheritIO().start().waitFor(), 0)
        val saved = design.copy(top = "", params = Map.empty, instance = Some("instance_test.json"))
        val job = saved.formal(depth = 8, solver = "z3")
        val proof = job.prove(capture).expect(Proved)
        val instance = dir.resolve("instance_test.json")
        val original = Json.parse(Files.readString(instance)).asInstanceOf[ObjectNode]
        def altered(): FormalResult =
          FormalResponse(proof.report, 0, "").job(job, "prove", NullNode.getInstance(),
            Formal.document(Seq(capture)))
        val changed = original.deepCopy()
        changed.path("parameters").asInstanceOf[ObjectNode].put("T_WIDTH", "9")
        Files.writeString(instance, Json.render(changed))
        intercept[FormalException](altered())
        Files.writeString(instance, Json.render(original.put("top", "Other")))
        intercept[FormalException](altered())
      }
    }

    test("a symbolic initial value cannot produce a confirmed four-state replay") {
      withFormalDir { dir =>
        val input = dir.resolve("symbolic_test.syl")
        Files.writeString(input, """
          cell Top(clk: in Clock, d: in Bit) -> q: Bit {
            reg held: Bit
            next held := d
            q := held
          }
        """)
        val job = Design(input.toString, "Top", cwd = dir).formal(depth = 4, solver = "z3")
        val result = job.bmc(check("enabled", port("q"))).expect(Failed)
        assertEquals(result.nativeStatus, Some("unavailable"))
        assertEquals(result.counterexample, None)
        intercept[FormalException](result.replay())
      }
    }

    test("source assertions and boolean parameters survive native replay") {
      withFormalDir { dir =>
        val design = Design(examples.resolve("verification/backpressure_test.syl").toString,
          "BackpressureProbe", Map("INJECT" -> true), cwd = dir)
        val result = design.formal(depth = 8, solver = "z3").bmc().expect(Failed)
        assertEquals(result.failure.get.path, "BackpressureProbe.assert[0]")
        assertEquals(result.replay().expect(Reproduced).failure, result.failure)
      }
    }

    test("an overlaid ROM reads 255 in simulation while its source model checks zero in the bounded prefix") {
      withFormalDir { dir =>
        Files.writeString(dir.resolve("rom_test.syl"), """
          cell Top(clk: in Clock, rst: in Reset) -> q: UInt<8> {
            mem storage: [2] UInt<8> = [0, 0]
            q := mem_read_comb(storage, 0)
          }
        """)
        Files.writeString(dir.resolve("words_test.hex"), "ff\n00\n")
        val overlay = Design("rom_test.syl", "Top", cwd = dir,
          memInits = Map("storage" -> "words_test.hex"))
        overlay.sim() { dut => assertEquals(dut.peek("q").toInt, 255) }
        val zero = check("zero", port("q") === bits(0, 8))
        val ones = check("allones", port("q") === bits(255, 8))
        intercept[IllegalArgumentException](overlay.formal(solver = "z3").bmc(zero))
        val source = overlay.copy(memInits = Map.empty)
        source.sim() { dut => assertEquals(dut.peek("q").toInt, 0) }
        val job = source.formal(depth = 5, solver = "z3")
        job.bmc(zero).expect(Bounded)
        val bad = job.bmc(ones).expect(Failed)
        bad.replay().expect(Reproduced)
        intercept[IllegalArgumentException](overlay.replay(bad.counterexample.get))
      }
    }

    test("a relocated standalone instance requires the compiler's exact new canonical top") {
      withFormalDir { dir =>
        val source = dir.resolve("register_test.syl")
        Files.writeString(source, """
          cell Sample<W: nat = 4>(clk: in Clock, rst: in Reset, d: in UInt<W>) -> q: UInt<W> {
            reg held: UInt<W> reset(rst, 0)
            next held := d
            q := held
          }
        """)
        val design = Design("register_test.syl", "Sample", Map("W" -> 8), cwd = dir)
        val cmd = design.command("instance") ++ Vector("--out", "saved_test.json")
        assertEquals(new ProcessBuilder(cmd.asJava).directory(dir.toFile).inheritIO().start().waitFor(), 0)
        val moved = Files.createDirectory(dir.resolve("another")).resolve(source.getFileName)
        Files.move(source, moved)
        val saved = Design("another/register_test.syl", instance = Some("saved_test.json"), cwd = dir)
        val job = saved.formal(depth = 5, solver = "z3")
        val captured = check("capture", port("q") === port("d").past)
        val proof = job.prove(captured).expect(Proved)
        assertEquals(proof.report.path("top").stringValue(), "another.register_test.Sample")
        val bad = job.bmc(check("wrong", port("q") === port("d"))).expect(Failed)
        bad.replay().expect(Reproduced)
        saved.replay(Path.of("missing_test.json")).expect(Invalid)
        val fake = proof.report.deepCopy().asInstanceOf[ObjectNode]
        fake.put("top", "unrelated.register_test.Sample")
        val evidence = fake.deepCopy()
        evidence.remove("out_dir")
        Files.writeString(proof.outDir.get.resolve("result.json"), Json.render(evidence))
        intercept[FormalException] {
          FormalResponse(fake, 0, "").job(job, "prove", NullNode.getInstance(), Formal.document(Seq(captured)))
        }
      }
    }

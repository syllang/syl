package syltest

import java.nio.charset.StandardCharsets.UTF_8
import java.nio.file.{FileAlreadyExistsException, Files, Path}

class RealSimRecordingTests extends munit.FunSuite:
  import LiveFixtures.*

  test("resolve dotted input handles through the compiler and record physical drives") {
    temporary { dir =>
      val record = dir.resolve("handles_test.jsonl")
      skid.sim(Some(record)) { dut =>
        dut.reset(drive = idle)
        val payload = dut / "up" / "payload"
        payload.poke(34)
        payload.expect(34)
        dut.step(drive = Map("up.valid" -> true, "CheckedSkid.up.payload" -> 17))
        assertEquals((dut / "down" / "payload").peek().toInt, 17)
        val before = (dut.steps, dut.cycle)
        intercept[IllegalArgumentException] {
          dut.transaction(drive = Map("up_payload" -> 1, "up.payload" -> 2))
        }
        intercept[SimulationFailure]((dut / "buffered" / "head").poke(55))
        intercept[SimulationFailure]((dut / "down" / "payload").poke(55))
        assertEquals((dut.steps, dut.cycle), before)
        assertEquals(payload.peek().toInt, 17)
      }
      val requests = Files.readString(record).linesIterator.map(Json.parse)
        .filter(_.has("request")).map(_.path("request")).toList
      assert(requests.exists(_.path("op").stringValue("") == "describe"))
      val drives = requests.filter(_.has("drive")).map(_.path("drive"))
      assert(drives.exists(_.path("up_payload").stringValue("") == "100010"))
      assert(drives.forall(d => !d.has("up.payload") && !d.has("CheckedSkid.up.payload")))
      assertEquals(skid.replaySession(record).failure, None)
    }
  }

  test("record accepted operations only, preserve files and verify a terminal mismatch") {
    temporary { dir =>
      val file = dir.resolve("fault_test.jsonl")
      val error = intercept[SimulationFailure] {
        skid.sim(record = Some(file)) { dut =>
          dut.describe("buffered.head")
          dut.signals("buffered.", pageSize = 2)
          dut.reset(drive = idle)
          intercept[SimulationFailure](dut.poke("buffered.tail", 0))
          dut.step(drive = Map("up_valid" -> 1, "up_payload" -> 17))
          assertEquals(dut.peek("buffered.head").toInt,17)
          dut.expect("buffered.head",18)
        }
      }
      assertEquals(error.code,"mismatch")
      assertEquals(error.expected,Some("00010010"))
      assertEquals(error.actual,Some("00010001"))
      assertEquals(error.path,Some("buffered.head"))
      assert(error.location.exists(_.uri.startsWith("syl-module:")))
      val result = skid.replaySession(file)
      assertEquals(result.steps,error.step)
      assertEquals(result.cycle,error.cycle)
      assertEquals(result.failure.flatMap(_.actual),error.actual)
      assertEquals(result.failure.flatMap(_.location),error.location)
      val original = Files.readString(file)
      assert(!original.contains("\"invalid\""))
      assertEquals(original.linesIterator.size.toLong, result.requests + 2)
      intercept[FileAlreadyExistsException](skid.open(Some(file)))
      assertEquals(Files.readString(file),original)
      // A changed terminal observation and an expected failure that no longer
      // occurs must both be rejected, even with unchanged cycle and path.
      for changed <- Seq(
        original.replace(""""actual":"00010001"""", """"actual":"00010101""""),
        original.replace(""""buffered.head":"10010"""", """"buffered.head":"10001"""")
      ) do
        assertNotEquals(changed, original)
        Files.writeString(file, changed)
        intercept[ReplayError](skid.replaySession(file))
      val lines = original.linesIterator.toVector
      val extra = lines.dropRight(1) :+ lines(1) :+ s"""{"end":${result.requests + 1}}"""
      Files.writeString(file, extra.mkString("", "\n", "\n"))
      intercept[ReplayError](skid.replaySession(file))
    }
  }

  test("a host assertion still closes the session and records only completed hardware interactions") {
    temporary { dir =>
      val file = dir.resolve("host_test.jsonl")
      intercept[AssertionError] {
        skid.sim(record = Some(file)) { dut =>
          dut.reset(drive = idle)
          throw AssertionError("external comparison")
        }
      }
      val result = skid.replaySession(file)
      assertEquals(result.failure,None)
      assertEquals(result.requests,2L)
      val empty = dir.resolve("empty_test.jsonl")
      skid.sim(record = Some(empty))(_ => ())
      assertEquals(skid.replaySession(empty),ReplayReport(0,0,0,None))
    }
  }

  test("strict JSON, complete receipts and exact termination are required") {
    temporary { dir =>
      val file = dir.resolve("shape_test.jsonl")
      val design = local("Echo")
      design.sim(record = Some(file))(_.transaction(drive = Map("data" -> 2),read = Seq("value")))
      assertEquals(design.replaySession(file).steps,1L)
      val text = Files.readString(file)
      val changed = Seq(
        "\"end\":1" -> "\"end\":true", "\"end\":1" -> "\"end\":1.0",
        "\"end\":1" -> "\"end\":0", "\"end\":1" -> "\"end\":1,\"extra\":0",
        "\"ok\":true" -> "\"ok\":1", "\"ok\":true" -> "\"ok\":true,\"ok\":true",
        "\"data\":\"10\"" -> "\"data\":\"10\",\"data\":\"10\"",
        "\"cycle\":0" -> "\"cycle\":false", "\"strict_unique\":false" -> "\"strict_unique\":0",
        "\"value\":\"0010\"" -> "\"value\":\"0011\"",
        "\"op\":\"step\"" -> "\"op\":\"close\"",
        "\"repeat\":1" -> "\"repeat\":true",
        "\"repeat\":1" -> "\"repeat\":1,\"other\":true",
        "\"reply\":" -> "\"unexpected\":null,\"reply\":",
        "\"request\":" -> "\"request\":null,\"other\":",
        "\"schema_version\":1" -> "\"schema_version\":1.0",
        "\"read\":[\"value\"]" -> "\"read\":[\"value\",\"value\"]"
      ).map((before, after) => text.replace(before,after))
      val incomplete = Seq("", text.dropRight(1), text + "x", text + "\n",
        text.linesIterator.take(2).mkString("", "\n","\n"))
      for invalid <- changed ++ incomplete do
        assertNotEquals(invalid,text)
        Files.writeString(file,invalid)
        intercept[ReplayError](design.replaySession(file))
      Files.write(file,Array(0xff.toByte) ++ text.getBytes(UTF_8))
      intercept[ReplayError](design.replaySession(file))
    }
  }

  test("initial memory reads and rejections never settle unrelated unknown outputs") {
    temporary { dir =>
      val file = dir.resolve("initial_memory_test.jsonl")
      val strict = fifo.copy(failOnX = true)
      strict.sim(record = Some(file)) { dut =>
        intercept[IllegalArgumentException](dut.memory("storage", -1L))
        intercept[IllegalArgumentException](dut.memory("storage", 0x100000000L))
        for (path, address, count) <- Seq(("missing", 0L, 1), ("storage", 3L, 2),
            ("storage", 0xffffffffL, 1)) do
          val err = intercept[SimulationFailure](dut.readMemory(path, address, count))
          assert(!err.terminal)
          assertEquals((err.code, err.step, err.cycle), ("invalid", 0L, 0L))
        val page = dut.readMemory("storage", 0, 4)
        assert(page.forall(_.bits == "xxxxxxxx"))
        assertEquals(dut.memory(page.canonicalPath, 1), page(1))
        assertEquals((dut.steps, dut.cycle), (0L, 0L))
      }
      val ops = Files.readString(file).linesIterator.map(Json.parse).filter(_.has("request"))
        .map(_.path("request").path("op").stringValue()).toList
      assertEquals(ops, List("memory", "memory"))
      assertEquals(strict.replaySession(file), ReplayReport(2L, 0L, 0L, None))
    }
  }

  test("changed source, memory overlays, settings and returned words invalidate verification") {
    temporary { dir =>
      val file = dir.resolve("fifo_test.jsonl")
      fifo.sim(record = Some(file)) { dut =>
        dut.step(drive = Map("rst" -> 1, "push" -> 0, "pop" -> 0, "wdata" -> 0))
        dut.readMemory("storage",0,4)
      }
      assertEquals(fifo.replaySession(file).requests,2L)
      intercept[ReplayError](fifo.copy(strictUnique = true).replaySession(file))
      val raw = Files.readString(file)
      Files.writeString(file, raw.replace("xxxxxxxx","xxxxxxxz"))
      intercept[ReplayError](fifo.replaySession(file))

      val rom = dir.resolve("rom_test.syl")
      Files.writeString(rom,"""cell Rom(clk:in Clock)->y:UInt<8> {
        @mem_init_file("image_test.hex")
        mem storage:[2] UInt<8>
        y:=mem_read_comb(storage,0)
      }""")
      val hex = dir.resolve("words_test.hex")
      Files.writeString(hex,"11\n22\n")
      val design = Design("rom_test.syl","Rom",cwd = dir,resources = Map("image_test.hex" -> "words_test.hex"))
      val romFile = dir.resolve("rom_test.jsonl")
      design.sim(Some(romFile)) { dut =>
        assertEquals(dut.memory("storage", 1).toInt, 34)
        assertEquals((dut.steps, dut.cycle), (0L, 0L))
        assertEquals(dut.peek("y").toInt, 17)
        assertEquals((dut.steps, dut.cycle), (1L, 0L))
      }
      assertEquals(design.replaySession(romFile), ReplayReport(2L, 1L, 0L, None))
      Files.writeString(hex,"11\n33\n")
      intercept[ReplayError](design.replaySession(romFile))
      design.copy(memInits = Map("storage" -> "words_test.hex")).sim() { dut =>
        assertEquals(dut.memory("storage",1).toInt,51)
        assertEquals((dut.steps, dut.cycle), (0L, 0L))
      }
      Files.writeString(hex,"11\n22\n")
      Files.writeString(rom, Files.readString(rom).replace("storage,0","storage,1"))
      intercept[ReplayError](design.replaySession(romFile))
    }
  }

  test("the caller selects a concrete instance independently from the recording") {
    temporary { dir =>
      val source = "examples/std/skid.syl"
      val saved = dir.resolve("saved_test.json")
      val process = new ProcessBuilder(skid.executable, "instance", source, "--top", "SkidBuffer",
        "--param","T_WIDTH=8","--out",saved.toString).directory(root.toFile).inheritIO().start()
      assertEquals(process.waitFor(),0)
      val design = Design(source, instance = Some(saved.toString), cwd = root)
      val record = dir.resolve("instance_test.jsonl")
      design.sim(Some(record)) { dut =>
        dut.reset(drive = idle)
        assertEquals(dut.ports("up_payload").width,8)
        assert(dut.top.endsWith(".SkidBuffer"))
      }
      assertEquals(design.replaySession(record).cycle,1L)
      intercept[IllegalArgumentException](design.copy(params = Map("T_WIDTH" -> 4)))
    }
  }

package syltest

import java.nio.file.{Files, Path}

class TransportTests extends munit.FunSuite:
  import LiveFixtures.*

  private val ready = s"""{"event":"ready","schema_version":1,"top":"Echo","ports":[],
    "strict_unique":false,"fail_on_x":false,"source_sha256":"${"a"*64}",
    "memory_sha256":"${"b"*64}"}""".replace("\n","")

  private def host(dir: Path, body: String, greeting: String = ready): Design =
    val script = Files.writeString(dir.resolve("mock_test.sh"),
      s"""#!/bin/sh
         |printf '%s\\n' '$greeting'
         |IFS= read -r request
         |$body
         |""".stripMargin)
    assert(script.toFile.setExecutable(true))
    Design(top = "Echo", cwd = dir, executable = script.toString, timeoutMs = 2000)

  test("timeout never resends a request or finalizes a partial recording") {
    temporary { dir =>
      val record = dir.resolve("timeout_test.jsonl")
      val hostDesign = host(dir, "echo accepted >> sent_test.txt\nsleep 60").copy(timeoutMs = 500)
      val session = hostDesign.open(Some(record))
      intercept[SessionTimeout](session.transaction())
      intercept[ProtocolError](session.transaction())
      assertEquals(Files.readString(dir.resolve("sent_test.txt")),"accepted\n")
      assertEquals(Files.readString(record).linesIterator.size,1)
    }
  }

  test("a child that does not consume a large request also times out") {
    temporary { dir =>
      val design = host(dir, "sleep 60")
      val script = Path.of(design.executable)
      Files.writeString(script, Files.readString(script).replace("IFS= read -r request",""))
      val dut = design.copy(timeoutMs = 500).open()
      intercept[SessionTimeout](dut.poke("data", "1" * 900000))
    }
  }

  test("unexpected exit and a nonzero exit after a close acknowledgment both fail") {
    temporary { dir =>
      val end = intercept[ProcessError] {
        host(dir, "head -c 100000 /dev/zero >&2\necho marker >&2\nexit 9").sim()(_.transaction())
      }
      assertEquals(end.exitCode,Some(9))
      assert(end.diagnostics.endsWith("marker\n"))
      assert(end.diagnostics.length <= 65536)
      val closed = intercept[ProcessError] {
        host(dir,"echo '{\"ok\":true}'\nexit 9").sim()(_ => ())
      }
      assertEquals(closed.exitCode,Some(9))
    }
  }

  test("invalid and incomplete replies cannot advance the session or hide a host failure") {
    temporary { dir =>
      for reply <- Seq(
        """{"ok":true,"ok":true}""",
        """{"ok":true,"step":1,"cycle":false,"values":{}}""",
        """{"ok":true,"step":1,"cycle":0,"values":{"extra":"01"}}""",
        """{"ok":true,"step":2,"cycle":0,"values":{}}""",
        """{"ok":true,"step":1,"cycle":0,"values":{},"logs":[]}""",
        """{"ok":false,"step":1,"cycle":0,"terminal":false,"error":{"code":"invalid","phase":"validate","message":"wrong step"}}"""
      ) do
        intercept[SylException] {
          host(dir, s"echo '$reply'").sim()(_.transaction())
        }
      intercept[SylException] {
        host(dir,"printf '%s' '{\"ok\":true}'").sim()(_ => ())
      }
      intercept[ProtocolError] {
        host(dir,"exit 0",ready.replace("\"fail_on_x\":false","\"fail_on_x\":0")).sim()(_ => ())
      }
      val e = intercept[AssertionError] {
        host(dir,"echo invalid").sim()(_ => throw AssertionError("first failure"))
      }
      assertEquals(e.getMessage,"first failure")
    }
  }

  test("only a clean EOF and the exact exit code can complete a recording or replay") {
    for terminal <- Seq(true, false) do temporary { dir =>
      val reply = if terminal then
        """{"ok":false,"terminal":true,"step":1,"cycle":0,"error":{"code":"runtime","phase":"drive","message":"bad"}}"""
      else """{"ok":true}"""
      val status = if terminal then 1 else 0
      def child(ending: String): Design =
        host(dir, s"echo '$reply'\n$ending").copy(timeoutMs = 500)
      def capture(design: Design, file: Path): Unit =
        design.sim(Some(file)) { dut => if terminal then dut.transaction() }
      val complete = dir.resolve("complete_test.jsonl")
      def valid = child(s"exit $status")
      if terminal then intercept[SimulationFailure](capture(valid, complete))
      else capture(valid, complete)
      assertEquals(valid.replaySession(complete).failure.nonEmpty, terminal)

      val wrong = Seq(
        s"exit ${1 - status}", "exit 2", "kill -TERM $$",
        s"""echo '{"ok":true}'\nexit $status""", s"printf x\nexit $status",
        "exec sleep 60"
      )
      for (ending, index) <- wrong.zipWithIndex do
        val partial = dir.resolve(s"partial_${index}_test.jsonl")
        val invalid = child(ending)
        if ending == "exec sleep 60" then intercept[SessionTimeout](capture(invalid, partial))
        else
          val error = intercept[ProcessError](capture(invalid, partial))
          if ending == "exit 2" then assertEquals(error.exitCode, Some(2))
        assert(!Files.readString(partial).linesIterator.exists(line => Json.parse(line).has("end")))
        intercept[ReplayError](invalid.replaySession(complete))
        intercept[ReplayError](valid.replaySession(partial))
    }
  }

  test("the last reply, EOF and exit share one deadline when recording and replaying") {
    val mismatch = """{"code":"mismatch","phase":"expect","path":"q","expected":"1","actual":"0","message":"bad value"}"""
    val assertion = """{"code":"assertion","phase":"rising","path":"guard","attempted_cycle":1,"message":"bad guard"}"""
    for failure <- Seq(None, Some(mismatch), Some(assertion)) do temporary { dir =>
      val reply = failure match
        case None => """{"ok":true}"""
        case Some(error) => s"""{"ok":false,"terminal":true,"step":1,"cycle":0,"error":$error}"""
      val status = if failure.isEmpty then 0 else 1
      def delayed(seconds: String): Design =
        // Exercise both a late EOF and an immediate EOF followed by a late exit.
        val eof = if failure.contains(assertion) then "exec 1>&-" else ""
        host(dir, s"sleep $seconds\necho '$reply'\n$eof\nsleep $seconds\nexit $status")
          .copy(timeoutMs = 1500)
      def capture(design: Design, file: Path): Unit =
        design.sim(Some(file)) { dut => if failure.nonEmpty then dut.transaction() }

      val complete = dir.resolve("complete_test.jsonl")
      val fast = delayed("0.10")
      if failure.nonEmpty then intercept[SimulationFailure](capture(fast, complete))
      else capture(fast, complete)
      assertEquals(fast.replaySession(complete).failure.nonEmpty, failure.nonEmpty)

      val partial = dir.resolve("partial_test.jsonl")
      val slow = delayed("0.94")
      intercept[SessionTimeout](capture(slow, partial))
      assert(!Files.readString(partial).linesIterator.exists(line => Json.parse(line).has("end")))
      val error = intercept[ReplayError](slow.replaySession(complete))
      assert(error.getCause.isInstanceOf[SessionTimeout])
    }
  }

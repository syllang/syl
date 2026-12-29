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

  test("unexpected output or a successful exit following a terminal reply is rejected") {
    temporary { dir =>
      val terminal = """{"ok":false,"terminal":true,"step":1,"cycle":0,"error":{"code":"runtime","phase":"drive","message":"bad"}}"""
      intercept[ProcessError] {
        host(dir,s"echo '$terminal'\nexit 0").sim()(_.transaction())
      }
      intercept[ProcessError] {
        host(dir,"echo '{\"ok\":true}'\necho extra").sim()(_ => ())
      }
    }
  }

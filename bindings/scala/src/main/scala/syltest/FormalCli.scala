package syltest

import java.nio.charset.StandardCharsets.UTF_8
import java.nio.file.Files
import java.util.concurrent.TimeUnit
import scala.jdk.CollectionConverters.*
import scala.util.control.NonFatal
import tools.jackson.databind.JsonNode

/** A CLI or protocol problem. Solver verdicts, including timeout, return a FormalResult. */
final class FormalException(
    reason: String, val diagnostics: String = "", val exitCode: Option[Int] = None,
    cause: Throwable = null
) extends SylException(if diagnostics.isBlank then reason else s"$reason\n$diagnostics", cause)

private[syltest] object FormalCli:
  def invoke(design: Design, args: Vector[String], deadlineMs: Long,
      document: Option[JsonNode]): FormalResponse =
    // Redirect both streams so compiler diagnostics cannot block a long-running job.
    val dir = Files.createTempDirectory("syltest-formal-")
    val stdout = dir.resolve("stdout")
    val stderr = dir.resolve("stderr")
    val props = dir.resolve("properties.json")
    try
      val command = args ++ document.toSeq.flatMap { doc =>
        Files.writeString(props, Json.render(doc))
        Seq("--properties", props.toAbsolutePath.toString)
      }
      val child = new ProcessBuilder(command.asJava).directory(design.cwd.toFile)
        .redirectOutput(stdout.toFile).redirectError(stderr.toFile).start()
      try
        child.getOutputStream.close()
        if !child.waitFor(deadlineMs, TimeUnit.MILLISECONDS) then
          throw FormalException("sylc exceeded its process deadline", new String(Files.readAllBytes(stderr), UTF_8))
        val code = child.exitValue()
        val diagnostics = new String(Files.readAllBytes(stderr), UTF_8)
        if (code != 0 && code != 1) || Files.size(stdout) == 0 then
          throw FormalException(s"sylc exited $code without a usable formal report", diagnostics, Some(code))
        try FormalResponse(Json.parse(Files.readString(stdout)), code, diagnostics)
        catch case NonFatal(e) => throw FormalException("invalid sylc JSON", diagnostics, Some(code), e)
      finally
        if child.isAlive then
          child.descendants().toList.asScala.reverseIterator.foreach(_.destroyForcibly())
          child.destroyForcibly().waitFor()
    catch
      case e: FormalException => throw e
      case NonFatal(e) => throw FormalException(s"cannot run ${args.head}: ${e.getMessage}", cause = e)
    finally
      Seq(props, stderr, stdout, dir).foreach(p => Files.deleteIfExists(p))

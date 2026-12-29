package syltest

import java.io.{ByteArrayOutputStream, InputStream, RandomAccessFile}
import java.nio.ByteBuffer
import java.nio.charset.StandardCharsets.UTF_8
import java.nio.file.{Files, Path}
import java.util.concurrent.{Callable, ExecutionException, Executors, TimeUnit, TimeoutException}
import scala.jdk.CollectionConverters.*
import scala.util.control.NonFatal
import tools.jackson.databind.JsonNode

final class SessionTimeout(val timeoutMs: Long)
    extends SylException(s"sylc did not complete the exchange within ${timeoutMs}ms")

final class ProcessError(message: String, val diagnostics: String, cause: Throwable = null,
                         val exitCode: Option[Int] = None)
    extends SylException(if diagnostics.isEmpty then message else s"$message\n$diagnostics", cause)

/** Both the child process and recordings require an LF after the last JSON
  * object. A readLine API would silently accept a truncated final line.
  */
private[syltest] final class Frames(input: InputStream):
  private val buf = new Array[Byte](16384)
  private var start = 0
  private var end = 0

  def atEnd: Boolean =
    if start == end then
      start = 0
      end = input.read(buf)
    end < 0

  def next(): JsonNode =
    val out = ByteArrayOutputStream()
    var complete = false
    while !complete do
      if atEnd then throw ProtocolError("unexpected EOF before a complete JSON line")
      var i = start
      while i < end && buf(i) != 10 do i += 1
      val size = i - start
      if out.size() + size >= 64 * 1024 * 1024 then
        throw ProtocolError("JSON line exceeds 64 MiB")
      out.write(buf, start, size)
      complete = i < end
      start = if complete then i + 1 else i
    val text = UTF_8.newDecoder().decode(ByteBuffer.wrap(out.toByteArray)).toString
    val node = Json.parse(text)
    if !node.isObject then throw ProtocolError("expected a JSON object")
    node

/** A single worker bounds both a blocked write and a missing reply. Never
  * repeat a request after a timeout, since its clocks may have fired already.
  */
private[syltest] final class Channel private (
    process: Process, stderr: Path, timeoutMs: Long
) extends AutoCloseable:
  private val worker = Executors.newSingleThreadExecutor((job: Runnable) =>
    val thread = Thread(job, "syltest-stdio")
    thread.setDaemon(true)
    thread
  )
  private val input = Frames(process.getInputStream)
  private val output = process.getOutputStream
  private var closed = false
  private var stderrTail = ""

  def diagnostics: String = stderrTail

  private def deadline(): Long = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs)

  private def timed[A](until: Long)(body: => A): A =
    def remaining: Long = until - System.nanoTime()
    try
      if remaining <= 0 then throw TimeoutException()
      val future = worker.submit(new Callable[A] {
        def call(): A = body
      })
      val result = future.get(remaining, TimeUnit.NANOSECONDS)
      if remaining <= 0 then throw TimeoutException()
      result
    catch
      case _: TimeoutException =>
        close()
        throw SessionTimeout(timeoutMs)
      case e: ExecutionException =>
        // An early EOF can race the operating system's exit notification.
        val grace = math.min(remaining, TimeUnit.MILLISECONDS.toNanos(100))
        val exited = process.waitFor(grace, TimeUnit.NANOSECONDS)
        val status = Option.when(exited)(process.exitValue())
        close()
        val suffix = status.fold("")(code => s" (sylc exited with $code)")
        throw ProcessError(e.getCause.getMessage + suffix, diagnostics, e.getCause, status)
      case e: InterruptedException =>
        close()
        Thread.currentThread.interrupt()
        throw e

  def greeting(): JsonNode = timed(deadline())(input.next())

  def exchange(request: JsonNode): Exchange =
    val data = Json.render(request).getBytes(UTF_8)
    require(data.length <= 1024 * 1024, "request exceeds 1 MiB")
    val until = deadline()
    val reply = timed(until) {
      output.write(data)
      output.write(10)
      output.flush()
      input.next()
    }
    Exchange(reply, until)

  // Validation decides whether this was the last reply. EOF and exit must
  // still fit within the deadline that started before the request was sent.
  final class Exchange(val reply: JsonNode, until: Long):
    def finish(terminal: Boolean): Unit =
      val status = try
        timed(until) {
          if !input.atEnd then throw ProtocolError("unexpected output after final reply")
          process.waitFor()
        }
      finally close()
      val expected = if terminal then 1 else 0
      if status != expected then
        throw ProcessError(s"expected sylc exit status $expected, got $status", diagnostics, exitCode = Some(status))

  override def close(): Unit =
    if !closed then
      closed = true
      try
        if process.isAlive then
          process.toHandle.descendants().iterator().asScala.foreach(_.destroyForcibly())
          process.toHandle.destroyForcibly()
          process.waitFor(1, TimeUnit.SECONDS)
        worker.shutdownNow()
        val file = RandomAccessFile(stderr.toFile, "r")
        try
          val bytes = new Array[Byte](math.min(file.length(), 65536L).toInt)
          file.seek(file.length() - bytes.length)
          file.readFully(bytes)
          stderrTail = String(bytes, UTF_8)
        finally file.close()
      finally Files.deleteIfExists(stderr)

private[syltest] object Channel:
  def start(design: Design): Channel =
    val command = design.simulationCommand
    val stderr = Files.createTempFile("syltest-", ".err")
    try
      val child = ProcessBuilder(command.asJava)
        .directory(design.cwd.toFile).redirectError(stderr.toFile).start()
      new Channel(child, stderr, design.timeoutMs)
    catch
      case NonFatal(error) =>
        Files.deleteIfExists(stderr)
        throw ProcessError(s"cannot start ${design.executable}: ${error.getMessage}", "", error)

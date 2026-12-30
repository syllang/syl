package syltest

class SylException(message: String, cause: Throwable = null)
    extends RuntimeException(message, cause)

final class ProtocolError(message: String, cause: Throwable = null)
    extends SylException(message, cause)

final class ReplayError(message: String, cause: Throwable = null)
    extends SylException(message, cause)

final class WaitTimeout(val pulses: Int)
    extends SylException(s"condition unsatisfied after $pulses pulses")

final case class Location(uri: String, byteStart: Long, byteEnd: Long, line: Int, column: Int)
final case class SimWarning(code: String, path: String, cycle: Long, message: String,
                            location: Option[Location])

/** A validation rejection can be corrected. A terminal simulator failure
  * ends this session and retains evidence from its last step.
  */
final class SimulationFailure(
    val code: String,
    val phase: String,
    val message: String,
    val terminal: Boolean,
    val step: Long,
    val cycle: Long,
    val attemptedCycle: Option[Long],
    val path: Option[String],
    val expected: Option[String],
    val actual: Option[String],
    val location: Option[Location],
    val logs: Vector[String],
    val logsTruncated: Boolean,
    val warnings: Vector[SimWarning],
    val warningsTruncated: Boolean
) extends SylException(s"$code at step $step, cycle $cycle ($phase): $message")

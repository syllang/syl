package syltest

type DriveValue = Parameter | String | LogicValue

/** Exact-width, MSB-first four-state data. Numeric conversions never
  * substitute zero for an unknown bit or silently truncate a wide word.
  */
final case class LogicValue(bits: String):
  require(bits.nonEmpty && bits.forall("01xz".contains(_)), "expected a nonempty 01xz string")
  def width: Int = bits.length
  def hasUnknown: Boolean = bits.exists(b => b == 'x' || b == 'z')
  def toBigIntOption: Option[BigInt] = Option.unless(hasUnknown)(BigInt(bits, 2))
  def toBigInt: BigInt =
    toBigIntOption.getOrElse(throw ArithmeticException(s"unknown bits in $bits"))
  def toLong: Long = toBigInt.bigInteger.longValueExact()
  def toInt: Int = toBigInt.bigInteger.intValueExact()
  def toBoolean: Boolean =
    require(width == 1, "expected one bit")
    toInt == 1

object LogicValue:
  def apply(bits: String): LogicValue =
    new LogicValue(bits.replace('X', 'x').replace('Z', 'z'))

  private[syltest] def encode(value: DriveValue): String = value match
    case v: LogicValue => v.bits
    case bits: String => LogicValue(bits).bits
    case flag: Boolean => if flag then "1" else "0"
    case n: Int => unsigned(BigInt(n))
    case n: Long => unsigned(BigInt(n))
    case n: BigInt => unsigned(n)

  private def unsigned(number: BigInt): String =
    require(number.signum >= 0, "expected an unsigned value")
    number.toString(2)

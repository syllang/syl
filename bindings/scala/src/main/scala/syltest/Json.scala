package syltest

import tools.jackson.databind.{DeserializationFeature, JsonNode}
import tools.jackson.databind.json.JsonMapper
import tools.jackson.databind.node.{ArrayNode, ObjectNode}
import scala.util.control.NonFatal

private[syltest] object Json:
  private val mapper = JsonMapper.builder()
    .enable(DeserializationFeature.FAIL_ON_READING_DUP_TREE_KEY)
    .enable(DeserializationFeature.FAIL_ON_TRAILING_TOKENS)
    .enable(DeserializationFeature.USE_BIG_DECIMAL_FOR_FLOATS)
    .build()

  def parse(text: String): JsonNode =
    try
      val value = mapper.readTree(text)
      if value == null || value.isMissingNode then throw ProtocolError("missing JSON value")
      value
    catch
      case NonFatal(e) => throw ProtocolError(s"invalid JSON: ${e.getMessage}", e)

  def render(node: JsonNode): String = mapper.writeValueAsString(node)
  def obj(): ObjectNode = mapper.createObjectNode()
  def arr(): ArrayNode = mapper.createArrayNode()

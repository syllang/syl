'use strict'

// One request supplies all views. Re-query only after an explicit choice of
// top or instance. Both can be ambiguous in the same project.
async function inspect(client, params, choose, token) {
  const capability = client.initializeResult?.capabilities?.experimental?.sylInspect
  if (capability?.version !== 1 || capability.method !== 'syl/inspect') {
    throw new Error('Hardware navigation requires a matching syl_lsp. Check syl.lsp.path and reload the window.')
  }

  const request = { ...params }
  let choseTop = false
  while (!token.isCancellationRequested) {
    const reply = await client.sendRequest('syl/inspect', request, token)
    if (token.isCancellationRequested) return
    if (reply.kind === 'inspection' && reply.inspection?.schema_version === 1) {
      return reply.inspection
    }
    if (reply.kind === 'noSignal') return null
    const top = reply.kind === 'chooseTop'
    if ((top && choseTop) || (!top && (reply.kind !== 'chooseSignal' || !request.position))) {
      throw new Error('Unexpected hardware response. Check your Syl language server version.')
    }
    const title = top ? 'Select a top cell' : 'Select a signal instance'
    const selected = await choose(reply.candidates, { title }, token)
    if (!selected || token.isCancellationRequested) return
    if (top) {
      request.top = selected
      choseTop = true
    } else {
      request.signal = selected
      delete request.position
    }
  }
}

// A package lock failure can be published on a parent manifest outside
// the editor folder. Retain it until Syl clears that URI, even if another
// file publishes clean diagnostics in the meantime.
function updateLockErrors(active, uris, diagnostics) {
  const blocked = active.size > 0
  for (const uri of uris) {
    const errors = diagnostics?.get(uri)
    const locked = errors?.some(({ code }) => (code?.value ?? code) === 'E_DEPENDENCY_LOCK')
    if (locked) active.add(uri.toString())
    else active.delete(uri.toString())
  }
  return blocked !== (active.size > 0)
}

module.exports = { inspect, updateLockErrors }

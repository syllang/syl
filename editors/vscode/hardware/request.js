'use strict'

const { unexpected, stale, resume, edgePages, chooseInstance } = require('./pages')
const method = 'syl/inspect'

function supports(feature, version) {
  return feature?.version === version && feature.method === method
}

function inspection(data, request, continuation) {
  if (data?.schema_version !== (request.focus ? 2 : 1)) throw unexpected()
  if (request.focus) {
    // Never present an omitted hierarchy or unrelated crossings as a
    // complete design, and never switch to a different instance.
    if (typeof data.selected !== 'string' || !data.selected || (request.signal && request.signal !== data.selected) ||
      !Array.isArray(data.signals) || data.signals.length !== 1 || data.signals[0]?.id !== data.selected ||
      !Array.isArray(data.hierarchy) || !Array.isArray(data.cdc_edges) ||
      !Number.isSafeInteger(data.hierarchy_total) || data.hierarchy_total < data.hierarchy.length ||
      !Number.isSafeInteger(data.cdc_edges_total) || data.cdc_edges_total < data.cdc_edges.length) {
      throw unexpected()
    }
  }
  if (request.pageSize) return { ...data, pages: edgePages(data, request, continuation) }
  if (data.page) throw unexpected()
  return data
}

// Global views always request the entire v1 design. Older servers reject
// unknown fields, so only include focus after explicit capability negotiation.
async function inspect(client, params, choose, token, continuation) {
  const experimental = client.initializeResult?.capabilities?.experimental
  const capability = experimental?.sylInspectFocus
  let request = { ...params }
  if ((params.position || params.signal) && supports(capability, 2)) {
    request.focus = true
    const limit = capability.maxPageSize
    if (Number.isSafeInteger(limit) && limit > 0) request.pageSize = Math.min(64, limit)
  } else if (!supports(experimental?.sylInspect, 1)) {
    throw new Error('Hardware navigation requires a matching syl_lsp. Check syl.lsp.path and reload the window.')
  }
  if (continuation) request = resume(params, request.pageSize, continuation)

  let choseTop = false
  let candidates
  let chosenSnapshot
  while (!token.isCancellationRequested) {
    const reply = await client.sendRequest(method, request, token)
    if (token.isCancellationRequested) return
    if (((continuation || chosenSnapshot) && reply?.kind !== 'inspection') ||
      (candidates && reply?.kind !== 'chooseSignal') ||
      (chosenSnapshot && reply.inspection?.page?.snapshot !== chosenSnapshot)) throw stale()
    if (reply?.kind === 'inspection') return inspection(reply.inspection, request, continuation)
    if (reply?.kind === 'noSignal' && request.position) return null
    const top = reply?.kind === 'chooseTop'
    if ((top && choseTop) || (!top && (reply?.kind !== 'chooseSignal' || !request.position)) ||
      !Array.isArray(reply.candidates) || !reply.candidates.length ||
      !reply.candidates.every(item => typeof item === 'string' && item)) throw unexpected()

    if (!top && request.pageSize) {
      const choice = await chooseInstance(reply, request, candidates, choose, token)
      if (!choice || token.isCancellationRequested) return
      candidates = choice.link
      if (candidates) {
        request = candidates.request
      } else {
        // A signal starts a new connection stream. Candidate cursors and
        // the original UTF-16 position are not valid for an exact signal.
        chosenSnapshot = reply.page.snapshot
        request = { ...request, signal: choice.signal }
        delete request.position
        delete request.cursor
      }
      continue
    }

    if (reply.page) throw unexpected()
    const title = top ? 'Select a top cell' : 'Select a signal instance'
    const selected = await choose(reply.candidates, { title }, token)
    if (!selected || token.isCancellationRequested) return
    if (!reply.candidates.includes(selected)) throw unexpected()
    if (top) {
      request = { ...request, top: selected }
      choseTop = true
    } else {
      request = { ...request, signal: selected }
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

'use strict'

function unexpected() {
  return new Error('Unexpected hardware response. Check your Syl language server version.')
}

function stale() {
  return Object.assign(new Error('The Syl hardware snapshot changed.'), { code: -32801 })
}

function count(value) {
  return Number.isSafeInteger(value) && value >= 0
}

// Store opaque cursors and query identity only. Going back, including to the
// first page, revalidates the snapshot instead of showing cached source links.
function links(request, expected, page, length, identity) {
  if (!page || !count(page.offset) || !count(page.total) ||
    typeof page.snapshot !== 'string' || !page.snapshot ||
    length > request.pageSize || (!length && page.total)) throw unexpected()

  const { snapshot, offset, total, next } = page
  const end = offset + length
  if (end > total || (end === total ? next !== null : typeof next !== 'string' || !next)) {
    throw unexpected()
  }
  if (offset !== (expected?.offset ?? 0)) throw unexpected()
  if (expected && (snapshot !== expected.snapshot || total !== expected.total ||
    identity !== expected.identity)) throw stale()

  const previous = expected?.previous
  if (next === null) return { previous }
  for (let item = expected; item; item = item.previous) {
    if (item.request.cursor === next) throw unexpected()
  }
  const current = { request, snapshot, offset, total, identity, previous }
  return {
    previous,
    next: { ...current, request: { ...request, cursor: next }, offset: end, previous: current }
  }
}

function resume(params, pageSize, link) {
  const { request } = link
  if (request.pageSize !== pageSize ||
    params.textDocument.uri !== request.textDocument.uri ||
    params.textDocument.version !== request.textDocument.version) throw stale()
  return request
}

function edgePages(data, request, expected) {
  const { page } = data
  const [signal] = data.signals
  if (!count(page?.drivers) || !count(page.consumers) || page.total !== page.drivers + page.consumers ||
    !Array.isArray(signal.drivers) || !Array.isArray(signal.consumers)) throw unexpected()
  const length = signal.drivers.length + signal.consumers.length
  // Drivers precede consumers, with at most one page crossing the boundary.
  if (signal.drivers.length !== Math.max(0, Math.min(length, page.drivers - page.offset))) {
    throw unexpected()
  }
  const identity = JSON.stringify([data.top, data.selected, page.drivers, page.consumers])
  return links(request, expected, page, length, identity)
}

async function chooseInstance(reply, request, expected, choose, token) {
  const { page, candidates } = reply
  const pages = links(request, expected, page, candidates.length, 'candidates')
  const range = (page.offset + 1) + '–' + (page.offset + candidates.length) + ' of ' + page.total
  const items = candidates.map(label => ({ label, signal: label }))
  // A filter may only match another page. Keep navigation available even
  // when it hides all the current instances.
  if (pages.previous) {
    items.push({ label: '$(arrow-left) Previous instances', alwaysShow: true, link: pages.previous })
  }
  if (pages.next) items.push({ label: '$(arrow-right) Next instances', alwaysShow: true, link: pages.next })
  const selected = await choose(items, {
    title: 'Select a signal instance · ' + range,
    placeHolder: pages.previous || pages.next ? 'Filter this page, or choose a page below' : 'Filter instances'
  }, token)
  if (token.isCancellationRequested || !selected) return
  if (!items.includes(selected)) throw unexpected()
  return selected
}

module.exports = { unexpected, stale, resume, edgePages, chooseInstance }

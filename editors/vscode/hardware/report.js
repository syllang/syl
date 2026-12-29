'use strict'

const { createHash } = require('node:crypto')
const { fileURLToPath, pathToFileURL } = require('node:url')
const { inHistory, historyRange, valueAt, changeTree } = require('./history')

function compare(a, b) {
  return a.line - b.line || a.character - b.character
}

function validPoint(point) {
  return point && [point.line, point.character].every(n => Number.isSafeInteger(n) && n >= 0)
}

function text(value) {
  if (typeof value !== 'string') throw new Error('Invalid text in a Syl hardware report.')
  return value
}

function verifyContent(content, link) {
  if (createHash('sha256').update(content).digest('hex') !== link.sha256) {
    throw new Error('File contents differ from the hardware report. Regenerate the report to follow this link.')
  }
}

function embeddedSources(sources) {
  const embedded = new Map()
  for (const source of sources || []) {
    if (source.embedded_text == null) continue
    // A standard-library link is content-addressed, with a relative module
    // path for presentation. No part of this path is looked up on disk.
    const match = /^syl-std:\/\/\/([0-9a-f]{64})\/([a-zA-Z0-9_]+\/)*[a-zA-Z0-9_]+\.syl$/.exec(text(source.uri))
    if (!match || match[1] !== source.sha256) throw new Error('Invalid embedded Syl source URI.')
    verifyContent(text(source.embedded_text), source)
    embedded.set(new URL(source.uri).pathname, source.embedded_text)
  }
  return embedded
}

function normalizedUri(url) {
  // VS Code serializes custom schemes without an empty authority.
  return url.protocol === 'syl-std:' ? 'syl-std://' + url.pathname : pathToFileURL(fileURLToPath(url)).href
}

// Imported reports are data, never commands or URLs to open externally. A
// display-only filename, including one for an RTL stream, is not a source link.
function location(raw, digest, embedded) {
  if (!raw?.uri) return
  const url = new URL(text(raw.uri))
  const { start, end } = raw.range || {}
  const file = raw.uri.startsWith('file:///') && !/^[/\\]{2}/.test(fileURLToPath(url))
  const standard = url.protocol === 'syl-std:' && embedded?.has(url.pathname) &&
    url.pathname.split('/')[1] === digest
  if ((!file && !standard) || url.host || url.search || url.hash || !/^[0-9a-f]{64}$/.test(text(digest)) ||
      !validPoint(start) || !validPoint(end) || compare(start, end) > 0) {
    throw new Error('Invalid or unverified source link in the hardware report.')
  }
  return { uri: normalizedUri(url), range: { start, end }, sha256: digest }
}

function links(source, rtl) {
  const items = []
  if (source) items.push({ label: 'Syl source', icon: 'go-to-file', location: source })
  if (rtl) items.push({ label: 'Generated RTL', icon: 'file-code', location: rtl })
  return items
}

function rtlTree(data, mappings, embedded) {
  const hashes = new Map(data.sources.map(s => [s.uri, s.sha256]))
  const origin = loc => location(loc, hashes.get(loc?.uri), embedded)
  return data.modules.map(module => ({
    label: text(module.name), icon: 'symbol-module', description: text(module.file || 'stdout'),
    tooltip: module.canonical_path.join('.'), expanded: data.modules.length === 1,
    children: module.symbols.map(symbol => {
      const source = origin(symbol.source)
      const rtl = location(symbol.generated, module.sha256)
      const label = [...symbol.scope, text(symbol.name)].join('.')
      if (source && rtl) mappings.push({ label: module.name + ' · ' + label, source, rtl })
      const children = links(source, rtl)
      for (const frame of symbol.expansion_stack) {
        children.push({
          label: text(frame.instance), icon: 'references', description: text(frame.callable),
          location: origin(frame.source)
        })
      }
      const width = symbol.width && symbol.width + (symbol.width === '1' ? ' bit' : ' bits')
      const shape = symbol.depth ? symbol.depth + ' × ' + width : width
      return {
        label, icon: 'symbol-variable', location: rtl || source, children,
        description: [symbol.kind, symbol.direction, shape, symbol.target].filter(Boolean).join(' · '),
        tooltip: symbol.source_name ? text(symbol.source_name) : undefined
      }
    })
  }))
}

function alignment(kind, time) {
  return kind === 'fs' ? text(time) + ' fs' : text(kind).replaceAll('_', ' ') + ' ' + text(time)
}

function traceTree(data, mappings, embedded, history, time) {
  const signals = data.signals.map((signal, index) => {
    // Stable tree IDs keep a timeline expanded while its current sample changes.
    const id = 'trace/' + index
    const source = location(signal.source, signal.source?.sha256, embedded)
    const rtl = location(signal.rtl, signal.rtl?.sha256)
    if (source && rtl) mappings.push({ label: text(signal.path), source, rtl })
    const sample = history ? valueAt(signal.changes, time) : signal.value
    const value = text(sample ?? 'unavailable')
    const display = signal.compared ? 'left ' + value + ' · right ' + text(signal.compared.value) : value
    const children = links(source, rtl)
    if (history && signal.changes.length) children.push(changeTree(signal.changes, id))
    return {
      id, label: text(signal.path), icon: 'pulse', location: source || rtl, children,
      description: signal.width + (signal.width === 1 ? ' bit' : ' bits') + ' · ' + display,
      tooltip: display
    }
  })
  const { comparison, mismatch } = data
  if (!mismatch) {
    if (comparison?.equal) signals.unshift({
      label: 'Matched ' + text(comparison.samples) + ' samples', icon: 'check',
      description: text(comparison.alignment).replaceAll('_', ' ')
    })
    return signals
  }
  // The alignment coordinate can be an edge number or femtoseconds.
  // Show each recording's actual tick alongside its value.
  const signal = signals.find(s => s.label === mismatch.path)
  const context = mismatch.context.map(sample => ({
    label: alignment(mismatch.alignment, sample.time), icon: 'clock',
    description: 'Left #' + text(sample.left_tick) + ' ' + text(sample.left) +
      ' · Right #' + text(sample.right_tick) + ' ' + text(sample.right)
  }))
  return [{
    label: 'First mismatch at ' + alignment(mismatch.alignment, mismatch.time),
    description: text(mismatch.path), icon: 'error', expanded: true, location: signal?.location,
    children: [
      { label: 'Left tick ' + text(mismatch.left_tick), description: text(mismatch.left), icon: 'arrow-left' },
      { label: 'Right tick ' + text(mismatch.right_tick), description: text(mismatch.right), icon: 'arrow-right' },
      { label: 'Context', icon: 'history', children: context },
      ...(signal?.children.filter(item => item.location).map(item => ({ ...item })) || [])
    ]
  }, ...signals]
}

function coverageWarning(comparison) {
  if (comparison?.coverage?.complete !== false) return
  // A real mismatch in the shared prefix remains actionable. A matching
  // prefix cannot establish equality if either recording stopped early.
  if (comparison.equal) throw new Error('Incomplete coverage cannot establish that recordings match.')
  const reason = text(comparison.coverage.warning ?? '').trim()
  return reason ? 'Incomplete coverage (' + reason + ').' : 'Incomplete coverage. Only aligned samples were compared.'
}

function recordingWarning(data) {
  if (!data.signals.some(s => s.source?.uri || s.rtl?.uri)) return
  const verified = vcd => vcd?.provenance?.status === 'verified'
  const left = !verified(data.vcd)
  const right = data.comparison && !verified(data.comparison.vcd)
  if (!left && !right) return
  let which = 'the VCD'
  if (data.comparison) {
    which = left && right ? 'both VCDs' : (left ? 'the left VCD' : 'the right VCD')
  }
  return 'Source provenance is unverified for ' + which + '. Links check the files against this report.'
}

function parseReport(data) {
  try {
    return readReport(data)
  } catch (error) {
    if (error instanceof TypeError) throw new Error('Invalid source link or layout in the Syl hardware report.')
    throw error
  }
}

function readReport(data) {
  if (data?.schema_version !== 1 || !['syl.sourceMap', 'syl.trace'].includes(data.kind)) {
    throw new Error('Choose a version 1 Syl source map or trace report.')
  }
  const embedded = embeddedSources(data.sources)
  const title = name => [name, data.top].filter(Boolean).join(' · ')
  if (data.kind === 'syl.sourceMap') {
    const mappings = []
    return { description: title('RTL map'), roots: rtlTree(data, mappings, embedded), mappings, embedded }
  }
  const history = historyRange(data)
  const warnings = [coverageWarning(data.comparison), recordingWarning(data)]
  const warning = warnings.filter(Boolean).join('\n') || undefined
  const render = time => {
    const mappings = []
    const roots = traceTree(data, mappings, embedded, history, time)
    const description = data.comparison
      ? title('Trace · ticks ' + text(time) + ' and ' + text(data.comparison.at))
      : title('Trace · tick ' + text(time))
    return { description, roots, mappings, embedded, history, time, sample, warning }
  }
  function sample(time) {
    if (!history || !inHistory(time, history)) throw new Error('Tick is outside the recorded history.')
    return render(time)
  }
  return render(data.at)
}

function mappedTargets(mappings, uri, position) {
  const matches = []
  const document = normalizedUri(new URL(uri))
  for (const { label, source, rtl } of mappings) {
    for (const [from, to] of [[source, rtl], [rtl, source]]) {
      const { start, end } = from.range
      if (from.uri !== document || compare(position, start) < 0 || compare(position, end) >= 0) continue
      matches.push({ label, from, to })
    }
  }
  // A module's source span encloses all of its ports and statements. Keep
  // the innermost matches and preserve distinct specializations at one site.
  matches.sort((a, b) => compare(b.from.range.start, a.from.range.start) ||
    compare(a.from.range.end, b.from.range.end))
  const targets = new Map()
  let inner
  for (const item of matches) {
    const range = item.from.range
    if (inner && (compare(range.end, inner.end) > 0 ||
        (!compare(range.end, inner.end) && compare(range.start, inner.start) < 0))) continue
    inner = range
    const { to } = item
    const file = to.uri.startsWith('syl-std:') ? new URL(to.uri).pathname.split('/').slice(2).join('/') : fileURLToPath(to.uri)
    const description = file + ' (line ' + (to.range.start.line + 1) + ')'
    targets.set(JSON.stringify([to.uri, to.range]), { ...item, description })
  }
  return [...targets.values()]
}

module.exports = { parseReport, mappedTargets, verifyContent }

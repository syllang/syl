'use strict'

// Keep the protocol's instance IDs as keys. Names and declaration locations
// can be identical for different elaborations of the same cell.
function group(label, icon, children, expanded = false) {
  return { label, icon, children, expanded, description: String(children.length) }
}

function groupBy(items, key) {
  const groups = new Map()
  for (const item of items) {
    const value = key(item)
    if (!groups.has(value)) groups.set(value, [])
    groups.get(value).push(item)
  }
  return groups
}

function caption(value) {
  return value.replaceAll('_', ' ')
}

function latency(signal) {
  const { cycles, reason } = signal.latency
  if (cycles == null) return reason ? 'Unknown latency · ' + caption(reason) : 'Unknown latency'
  return cycles + (cycles === 1 ? ' cycle' : ' cycles')
}

function clockNames(signal) {
  const clocks = [...signal.clocks]
  if (signal.unknown_clock) clocks.push('unknown launch clock')
  if (signal.domain) clocks.push('domain ' + signal.domain)
  return clocks.join(', ') || 'No inferred clock'
}

function signalNode(signal, label = signal.id) {
  const width = signal.width + (signal.width === 1 ? ' bit' : ' bits')
  const shape = signal.depth == null ? width : signal.depth + ' × ' + width
  const description = [signal.kind, signal.is_clock && 'clock', shape].filter(Boolean).join(' · ')
  return {
    label, description, signal: signal.id, location: signal.source,
    icon: signal.kind === 'register' ? 'symbol-field' : 'symbol-variable',
    tooltip: [signal.id, description, latency(signal), clockNames(signal), signal.physical_name]
      .filter(Boolean).join('\n')
  }
}

function instanceNode(item, label) {
  const params = Object.entries(item.parameters).map(([k, v]) => k + '=' + v).join(', ')
  const prefix = item.kind === 'module' ? '' : item.kind + ' · '
  const description = prefix + item.module + (params ? '<' + params + '>' : '')
  const children = []
  if (item.definition) {
    children.push({
      label: 'Cell definition', icon: 'go-to-file', location: item.definition,
      description: item.canonical_path || item.module
    })
  }
  return {
    label, description, location: item.source || item.definition, icon: 'symbol-module',
    tooltip: [item.id, item.kind, description].join('\n'), expanded: !item.parent, children
  }
}

function hierarchy(data) {
  const children = groupBy(data.hierarchy, item => item.parent)
  const signals = groupBy(data.signals, s => s.instance)
  const build = item => {
    const label = item.parent && item.id.startsWith(item.parent + '.')
      ? item.id.slice(item.parent.length + 1)
      : item.id
    const node = instanceNode(item, label)
    for (const child of children.get(item.id) || []) node.children.push(build(child))
    for (const [kind, members] of groupBy(signals.get(item.id) || [], s => s.kind)) {
      node.children.push(group(kind, 'symbol-namespace', members.map(s => signalNode(s, s.name))))
    }
    return node
  }
  return (children.get(null) || []).map(build)
}

function clockDomains(data) {
  const signals = new Map(data.signals.map(s => [s.id, s]))
  const domains = new Map()
  const unknown = Symbol()
  for (const signal of data.signals) {
    // An opaque or uncharacterized launch may coexist with known clocks.
    const launches = new Set(signal.clocks)
    if (signal.is_clock && !launches.size) launches.add(signal.id)
    if (signal.unknown_clock) launches.add(unknown)
    if (!launches.size) launches.add(null)
    for (const clock of launches) {
      if (!domains.has(clock)) domains.set(clock, [])
      domains.get(clock).push(signalNode(signal))
    }
  }
  return [...domains].map(([clock, members]) => ({
    ...group(clock === unknown ? 'Unknown launch clock' : (clock || 'No inferred clock'), 'clock', members),
    signal: signals.get(clock)?.id, location: signals.get(clock)?.source
  }))
}

function crossings(data) {
  const signals = new Map(data.signals.map(s => [s.id, s]))
  return data.cdc_edges.map(edge => ({
    label: edge.from + ' → ' + edge.to, icon: 'arrow-swap', location: edge.source,
    description: [caption(edge.kind), (edge.source_clock || 'unknown') + ' → ' + edge.destination_clock,
      edge.evidence && caption(edge.evidence)].filter(Boolean).join(' · '),
    children: [edge.from, edge.to].map(id => signals.has(id)
      ? signalNode(signals.get(id))
      : { label: id, signal: id, icon: 'symbol-variable' })
  }))
}

function bits(range) {
  if (!range) return ''
  const bounds = range.low === range.high ? range.low : range.high + ':' + range.low
  return '[' + bounds + ']' + (range.dynamic ? ' (dynamic)' : '')
}

function dependencies(signal, key) {
  const driver = key === 'drivers'
  const icon = driver ? 'arrow-up' : 'arrow-down'
  const nodes = signal[key].map(site => ({
    label: site.signal || caption(site.kind), signal: site.signal, icon, location: site.source,
    description: [site.signal && caption(site.kind), caption(site.role),
      [bits(site.bits), bits(site.related_bits)].filter(Boolean).join(driver ? ' ← ' : ' → ')
    ].filter(Boolean).join(' · '),
    tooltip: site.expansions?.join(' → ') || undefined
  }))
  return group(driver ? 'Drivers' : 'Consumers', icon, nodes, true)
}

function paths(data) {
  const nodes = []
  if (data.truncated) {
    nodes.push({
      label: 'Path search truncated', icon: 'warning',
      tooltip: 'Adjust syl.hardware.maxDepth or syl.hardware.maxPaths to explore more paths.'
    })
  }
  for (const [direction, paths] of groupBy(data.paths, path => path.direction)) {
    const upstream = direction === 'upstream'
    const icon = upstream ? 'arrow-up' : 'arrow-down'
    nodes.push(group(upstream ? 'Upstream' : 'Downstream', icon, paths.map(path => ({
      label: path.signals.length <= 4
        ? path.signals.join(upstream ? ' ← ' : ' → ')
        : path.signals.at(-1) + ' · ' + (path.signals.length - 1) + ' hops',
      description: caption(path.stop), icon,
      children: path.signals.map((id, index) => ({
        label: id, signal: id, description: bits(path.bits?.[index]),
        location: path.locations[index], icon: 'symbol-variable'
      }))
    })), true))
  }
  return nodes
}

function selected(data) {
  const signal = data.signals.find(s => s.id === data.selected)
  if (!signal) throw new Error('The Syl server did not return the selected signal.')
  return signal
}

function details(data, pathsOnly) {
  const signal = selected(data)
  const children = [{
    label: latency(signal), icon: 'history',
    tooltip: 'Structural latency from top-level data inputs, measured in register boundaries.'
  }]
  if (!pathsOnly) {
    children.push(dependencies(signal, 'drivers'), dependencies(signal, 'consumers'))
    children.push({
      label: 'Clock domain', icon: 'clock',
      description: clockNames(signal)
    })
    if (signal.reset) {
      const { signal: id, mode, polarity } = signal.reset
      children.push({
        label: 'Reset', icon: 'debug-restart', signal: id,
        description: [id, caption(mode), caption(polarity)].join(' · ')
      })
    }
  }
  if (data.schema_version === 2) {
    const instances = data.hierarchy.map(item => instanceNode(item, item.id))
    children.push({
      ...group('Instance path', 'symbol-module', instances),
      description: instances.length + ' of ' + data.hierarchy_total + ' instances',
      tooltip: 'This instance and its ancestors. Use Show Instance Hierarchy for the full design.'
    }, {
      ...group('Related clock crossings', 'arrow-swap', crossings(data)),
      description: data.cdc_edges.length + ' of ' + data.cdc_edges_total + ' crossings',
      tooltip: 'Crossings involving this signal. Use Show Clock Domain Crossings for the full design.'
    })
  }
  children.push(...paths(data))
  if (pathsOnly && !data.paths.length) children.push({ label: 'No paths reported', icon: 'info' })
  return [{ ...signalNode(signal), children, expanded: true }]
}

function hardwareTree(mode, data) {
  switch (mode) {
    case 'hierarchy': return hierarchy(data)
    case 'domains': return clockDomains(data)
    case 'cdc': return crossings(data)
    case 'paths': return details(data, true)
    case 'signal': return details(data, false)
    default: throw new Error('Unknown Syl hardware view.')
  }
}

// Multiple dependencies can share a write site. Preserve all edges in the
// tree but visit each source selection only once in Go to Driver / Consumers.
function navigationTargets(data, key) {
  const signal = selected(data)
  const locations = new Map()
  for (const { source } of signal[key]) {
    if (source) locations.set(JSON.stringify([source.uri, source.range]), source)
  }
  return [...locations.values()]
}

module.exports = { hardwareTree, navigationTargets }

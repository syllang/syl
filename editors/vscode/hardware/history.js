'use strict'

// VCD times are decimal u64 strings. A JavaScript number would merge adjacent
// ticks for long traces. History ends at the reported sample, even if the VCD
// itself contains more events.
function timestamp(value) {
  return typeof value === 'string' && /^\d{1,20}$/.test(value) && BigInt(value) <= 18446744073709551615n
}

function inHistory(time, { start, end }) {
  return timestamp(time) && BigInt(start) <= BigInt(time) && BigInt(time) <= BigInt(end)
}

function validValue(value, width) {
  return typeof value === 'string' && value.length === width && /^[01xz]+$/i.test(value)
}

function historyRange(data) {
  if (!timestamp(data.at)) throw new Error('Invalid trace sample tick.')
  for (const signal of data.signals) {
    const { width, value, compared } = signal
    if (!Number.isSafeInteger(width) || width < 1 || (value !== null && !validValue(value, width)) ||
        (compared && !validValue(compared.value, width))) {
      throw new Error('Invalid signal width or four-state trace value.')
    }
  }
  if (!data.signals.some(s => s.changes != null)) return
  if (data.comparison || !data.signals.every(s => Array.isArray(s.changes))) {
    throw new Error('Trace history requires a change list for every signal in a single recording.')
  }
  const range = { start: data.vcd.start, end: data.at }
  if (!timestamp(range.start) || !inHistory(range.end, range)) throw new Error('Invalid trace time range.')
  for (const signal of data.signals) {
    let previous = -1n
    for (const { time, value } of signal.changes) {
      if (!inHistory(time, range) || BigInt(time) <= previous || !validValue(value, signal.width)) {
        throw new Error('Trace changes must contain settled values in increasing tick order.')
      }
      previous = BigInt(time)
    }
    if (valueAt(signal.changes, data.at) !== signal.value) {
      throw new Error('The sampled value differs from the change history of ' + signal.path + '.')
    }
  }
  return range
}

function valueAt(changes, time) {
  const tick = BigInt(time)
  let low = 0
  let high = changes.length
  while (low < high) {
    const mid = Math.floor((low + high) / 2)
    if (BigInt(changes[mid].time) <= tick) low = mid + 1
    else high = mid
  }
  // No assignment yet is distinct from an explicit X or Z value.
  return low ? changes[low - 1].value : null
}

function changeTree(changes, id) {
  const pageSize = 128
  const page = start => changes.slice(start, start + pageSize).map(event => ({
    id: id + '/' + event.time, label: 'Tick ' + event.time, tick: event.time, description: event.value, icon: 'clock'
  }))
  function rows() {
    if (changes.length <= pageSize) return page(0)
    const pages = []
    for (let i = 0; i < changes.length; i += pageSize) {
      const last = changes[Math.min(i + pageSize, changes.length) - 1]
      pages.push({
        id: id + '/page/' + i, label: 'Ticks ' + changes[i].time + ' – ' + last.time,
        icon: 'pulse', children: () => page(i)
      })
    }
    return pages
  }
  return { id: id + '/changes', label: 'Changes', icon: 'pulse', description: String(changes.length), children: rows }
}

module.exports = { inHistory, historyRange, valueAt, changeTree }

'use strict'

const assert = require('node:assert/strict')
const { createHash } = require('node:crypto')
const path = require('node:path')
const { pathToFileURL } = require('node:url')
const test = require('node:test')
const { mappedTargets, parseReport, verifyContent } = require('../hardware/report')
const { changeTree, inHistory } = require('../hardware/history')

const uri = file => pathToFileURL(path.resolve(file)).href
const digest = contents => createHash('sha256').update(contents).digest('hex')
const location = (name, line) => ({
  uri: uri(name), range: { start: { line, character: 2 }, end: { line, character: 4 } }
})
const source = location('top cell.syl', 1)
const rtl = location('top.sv', 2)
const sylHash = digest('cell Top() {}')
const rtlHash = digest('module Top; endmodule')

function sourceMap() {
  return {
    kind: 'syl.sourceMap', schema_version: 1, top: 'Top',
    sources: [{ uri: source.uri, sha256: sylHash }],
    modules: [{
      name: 'Top', file: 'top.sv', canonical_path: ['unit', 'Top'], sha256: rtlHash,
      symbols: [{
        kind: 'signal', name: 'q', source_name: 'q', scope: ['lane'], width: '4',
        generated: rtl, source, expansion_stack: [{ instance: 'm', callable: 'Mux', source }]
      }]
    }]
  }
}

test('RTL maps navigate in both directions using half-open ranges and exact file hashes', () => {
  const report = parseReport(sourceMap())
  const [signal] = report.roots[0].children
  assert.equal(signal.label, 'lane.q')
  assert.deepEqual(signal.children.map(c => c.label), ['Syl source', 'Generated RTL', 'm'])
  const [forward] = mappedTargets(report.mappings, source.uri, source.range.start)
  assert.equal(forward.to.uri, rtl.uri)
  assert.equal(mappedTargets(report.mappings, source.uri, source.range.end).length, 0)
  const [reverse] = mappedTargets(report.mappings, rtl.uri, rtl.range.start)
  assert.equal(reverse.to.uri, source.uri)
  verifyContent('cell Top() {}', reverse.to)
  verifyContent('module Top; endmodule', forward.to)
  assert.throws(() => verifyContent('modified', reverse.to), /Regenerate/)
  assert.throws(() => verifyContent('modified', forward.to), /Regenerate/)
})

test('stdout, display-only filenames and unverified or external report links never become navigation targets', () => {
  const input = sourceMap()
  const symbol = input.modules[0].symbols[0]
  symbol.generated = { uri: null, range: rtl.range }
  const report = parseReport(input)
  assert.equal(report.mappings.length, 0)
  assert.equal(report.roots[0].children[0].location.uri, source.uri)
  for (const uri of ['command:example', 'https://example.org/main.sv', 'file:main.sv', 'file://remote/main.sv', 'file:////remote/data']) {
    symbol.generated = { uri, range: rtl.range }
    assert.throws(() => parseReport(input))
  }
  symbol.generated = rtl
  input.sources = []
  assert.throws(() => parseReport(input))
  assert.throws(() => parseReport({ ...sourceMap(), schema_version: 2 }), /version 1/)
})

function trace() {
  return {
    kind: 'syl.trace', schema_version: 1, top: 'Top', at: '9007199254740995',
    vcd: { start: '9007199254740992', end: '9007199254740998' },
    signals: [{
      path: 'Top.q', width: 2, value: 'z0', source: { ...source, sha256: sylHash },
      rtl: { ...rtl, sha256: rtlHash },
      changes: [
        { time: '9007199254740993', value: 'x1' },
        { time: '9007199254740994', value: 'z0' }
      ]
    }]
  }
}

test('trace browsing preserves adjacent u64 ticks and unrecorded versus X/Z values', () => {
  const report = parseReport(trace())
  const [signal] = report.roots
  assert.equal(report.mappings[0].rtl.uri, rtl.uri)
  assert.equal(signal.description, '2 bits · z0')
  assert.equal(report.sample('9007199254740992').roots[0].description, '2 bits · unavailable')
  assert.equal(report.sample(signal.children[2].children()[0].tick).roots[0].description, '2 bits · x1')
  assert.equal(report.sample('9007199254740994').roots[0].description, '2 bits · z0')
  assert.throws(() => report.sample('9007199254740996'), /outside/)
  assert.equal(inHistory('18446744073709551616', report.history), false)
  assert.equal(inHistory('1.25', report.history), false)
  const changes = changeTree(Array.from({ length: 129 }, (_, index) => ({ time: String(index), value: 'x' })))
  assert.equal(changes.children()[1].children()[0].tick, '128')
})

test('a snapshot without changes offers no history, and inconsistent histories fail explicitly', () => {
  const snapshot = trace()
  delete snapshot.signals[0].changes
  snapshot.signals[0].rtl = { file: 'display-only.sv' }
  const report = parseReport(snapshot)
  assert.equal(report.history, undefined)
  assert.equal(report.mappings.length, 0)
  assert.throws(() => report.sample('9007199254740994'), /outside/)
  const reversed = trace()
  reversed.signals[0].changes.reverse()
  assert.throws(() => parseReport(reversed), /increasing/)
  const stale = trace()
  stale.signals[0].value = '11'
  assert.throws(() => parseReport(stale), /history/)
})

function mismatchTrace() {
  const comparison = trace()
  delete comparison.signals[0].changes
  comparison.at = '7'
  comparison.comparison = { at: '170', alignment: 'rising_edge', equal: false }
  comparison.signals[0].compared = { value: '01' }
  const sample = { time: '3', left_tick: '7', right_tick: '170', left: 'z0', right: '01' }
  comparison.mismatch = { path: 'Top.q', alignment: 'rising_edge', ...sample, context: [sample] }
  return comparison
}

test('comparison context distinguishes an alignment edge from both recording ticks', () => {
  const [mismatch, signal] = parseReport(mismatchTrace()).roots
  assert.equal(mismatch.label, 'First mismatch at rising edge 3')
  assert.equal(mismatch.location.uri, source.uri)
  assert.equal(mismatch.children[0].label, 'Left tick 7')
  assert.equal(mismatch.children[1].label, 'Right tick 170')
  assert.match(mismatch.children[2].children[0].description, /#7 z0 · Right #170 01/)
  assert.match(signal.description, /left z0 · right 01/)
})

test('a truncated comparison keeps the first mismatch and warns independently of source links', () => {
  const data = mismatchTrace()
  data.comparison.coverage = {
    complete: false, left_edges: '8', right_edges: '4',
    warning: 'unequal clock edge counts, left 8, right 4, compared 4 paired edges'
  }
  const linked = parseReport(data)
  assert.match(linked.warning, /Incomplete coverage.*compared 4 paired edges/)
  assert.match(linked.warning, /unverified for both VCDs/)
  delete data.signals[0].source
  delete data.signals[0].rtl
  const raw = parseReport(data)
  assert.equal(raw.mappings.length, 0)
  assert.equal(raw.roots[0].label, 'First mismatch at rising edge 3')
  assert.match(raw.warning, /Incomplete coverage.*left 8, right 4/)
  assert.doesNotMatch(raw.warning, /provenance/)
  data.comparison.coverage.warning = null
  assert.match(parseReport(data).warning, /Incomplete coverage/)
  data.comparison.equal = true
  delete data.mismatch
  data.comparison.samples = '4'
  assert.throws(() => parseReport(data), /Incomplete coverage/)
  data.comparison.coverage.complete = true
  assert.equal(parseReport(data).warning, undefined)
  assert.equal(parseReport(data).roots[0].label, 'Matched 4 samples')
})

test('an enclosing cell mapping does not hide ambiguous specialized signal mappings', () => {
  const inner = { label: 'a', source, rtl }
  const other = { label: 'b', source, rtl: location('top.sv', 4) }
  const parent = { label: 'cell', source: location('top cell.syl', 1), rtl: location('top.sv', 0) }
  parent.source.range.end.line = 10
  const targets = mappedTargets([parent, inner, other], source.uri, source.range.start)
  assert.deepEqual(targets.map(item => item.label), ['a', 'b'])
})

test('embedded standard sources require exact matching text, hash and URI for both report formats', () => {
  const embedded = { uri: 'syl-std:///' + sylHash + '/logic.syl', sha256: sylHash, embedded_text: 'cell Top() {}' }
  const map = sourceMap()
  map.sources = [embedded]
  map.modules[0].symbols[0].source = { ...source, uri: embedded.uri }
  map.modules[0].symbols[0].expansion_stack[0].source = map.modules[0].symbols[0].source
  const history = trace()
  history.sources = [embedded]
  history.signals[0].source = { ...map.modules[0].symbols[0].source, sha256: sylHash }
  for (const data of [map, history]) {
    const report = parseReport(data)
    assert.equal(report.embedded.get('/' + sylHash + '/logic.syl'), embedded.embedded_text)
    const codeUri = embedded.uri.replace('syl-std:///', 'syl-std:/')
    const [forward] = mappedTargets(report.mappings, codeUri, source.range.start)
    assert.equal(forward.to.uri, rtl.uri)
    const [reverse] = mappedTargets(report.mappings, rtl.uri, rtl.range.start)
    assert.equal(reverse.to.uri, embedded.uri)
    assert.throws(() => parseReport({ ...data, sources: [{ ...embedded, embedded_text: 'changed' }] }), /Regenerate/)
    assert.throws(() => parseReport({ ...data, sources: [{ ...embedded, uri: uri('unrelated.syl') }] }))
    assert.throws(() => parseReport({ ...data, sources: [{ ...embedded, sha256: rtlHash }] }))
    assert.throws(() => parseReport({ ...data, sources: [] }))
  }
})

test('trace sampling retains expansion identities and distinguishes hashes from VCD provenance', () => {
  const input = trace()
  const report = parseReport(input)
  assert.match(report.warning, /unverified for the VCD/)
  const [signal] = report.roots
  const [sampled] = report.sample('9007199254740993').roots
  assert.equal(signal.id, sampled.id)
  assert.equal(signal.children[2].id, sampled.children[2].id)
  assert.notEqual(signal.children[2].children()[0].id, sampled.children[2].children()[1].id)
  input.vcd.provenance = { status: 'verified' }
  assert.equal(parseReport(input).warning, undefined)
  delete input.signals[0].changes
  input.comparison = { at: input.at, vcd: { provenance: { status: 'unverified' } } }
  assert.match(parseReport(input).warning, /unverified for the right VCD/)
})

test('malformed reports fail before publishing incorrect signal values or clickable rows', () => {
  const wrong = trace()
  wrong.signals[0].changes[0].value = '2'
  assert.throws(() => parseReport(wrong), /settled/)
  const partial = trace()
  partial.signals.push({ path: 'Top.r', width: 1, value: null })
  assert.throws(() => parseReport(partial), /every signal/)
  assert.throws(() => parseReport({ ...trace(), at: '1e10' }), /tick/)
  assert.throws(() => parseReport({ ...trace(), signals: [{}] }), /width/)
  assert.throws(() => parseReport({ ...sourceMap(), modules: [{ name: 'Gate' }] }), /layout/)
})

test('the report reader rejects oversized files before JSON parsing and honours cancellation', async t => {
  const fs = require('node:fs/promises')
  const os = require('node:os')
  const { readReportFile } = require('../hardware/reportFile')
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'syl report '))
  t.after(() => fs.rm(root, { recursive: true, force: true }))
  const file = path.join(root, 'data.json')
  const token = { isCancellationRequested: false }
  await fs.writeFile(file, JSON.stringify(trace()))
  assert.equal((await readReportFile(file, token)).mappings.length, 1)
  await fs.writeFile(file, Buffer.from([0xff]))
  await assert.rejects(readReportFile(file, token), /UTF-8 JSON/)
  await fs.truncate(file, 64 * 1024 * 1024 + 1)
  await assert.rejects(readReportFile(file, token), /64 MiB.*--signal/)
  await assert.rejects(readReportFile(root, token))
  token.isCancellationRequested = true
  assert.equal(await readReportFile(file, token), undefined)
})

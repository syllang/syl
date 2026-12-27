'use strict'

const assert = require('node:assert/strict')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { pathToFileURL } = require('node:url')
const test = require('node:test')
const { CancellationToken, CancellationTokenSource } = require('vscode-jsonrpc/node')
const { inspect, updateLockErrors } = require('../hardware/request')
const { hardwareTree, navigationTargets } = require('../hardware/model')
const { contributes } = require('../package.json')
const { server } = require('./server-test')

const capability = { version: 1, method: 'syl/inspect' }
const initializeResult = { capabilities: { experimental: { sylInspect: capability } } }
const selection = { line: 0, character: 1 }
const source = { uri: 'file:///design.syl', range: { start: selection, end: { line: 0, character: 5 } } }

test('the hardware menu and Explorer view refer to registered commands', () => {
  const commands = new Set(contributes.commands.map(item => item.command))
  for (const entries of Object.values(contributes.menus)) {
    for (const item of entries) if (item.command) assert.ok(commands.has(item.command), item.command)
  }
  assert.ok(contributes.views.explorer.some(view => view.id === 'syl.hardware'))
  assert.ok(contributes.menus['syl.hardwareActions'].some(item => item.command === 'syl.goToDriver'))
})

test('inspect resolves both top and instance explicitly and keeps the version and path bounds', async () => {
  const calls = []
  const responses = [
    { kind: 'chooseTop', candidates: ['first.Top', 'second.Top'] },
    { kind: 'chooseSignal', candidates: ['Top.a.q', 'Top.b.q'] },
    { kind: 'inspection', inspection: { schema_version: 1, selected: 'Top.b.q' } }
  ]
  const client = {
    initializeResult,
    async sendRequest(method, params, token) {
      assert.equal(method, 'syl/inspect')
      assert.equal(token, CancellationToken.None)
      calls.push({ ...params })
      return responses.shift()
    }
  }
  const base = { textDocument: { uri: source.uri, version: 2 }, top: 'Top', maxDepth: 4, maxPaths: 2 }
  const data = await inspect(client, { ...base, position: selection }, choices => choices[1], CancellationToken.None)
  assert.equal(data.selected, 'Top.b.q')
  assert.deepEqual(calls, [
    { ...base, position: selection },
    { ...base, top: 'second.Top', position: selection },
    { ...base, top: 'second.Top', signal: 'Top.b.q' }
  ])
})

test('a dismissed picker, cancelled request or server mismatch cannot choose a signal', async () => {
  const cancellation = new CancellationTokenSource()
  const params = { position: selection }
  const ask = async () => ({ kind: 'chooseSignal', candidates: ['Top.a.q', 'Top.b.q'] })
  assert.equal(await inspect({ initializeResult, sendRequest: ask }, params, () => undefined, cancellation.token), undefined)
  const sendRequest = async () => {
    cancellation.cancel()
    return { kind: 'inspection', inspection: { schema_version: 1 } }
  }
  assert.equal(await inspect({ initializeResult, sendRequest }, params, assert.fail, cancellation.token), undefined)
  await assert.rejects(inspect({}, params, assert.fail, CancellationToken.None), /syl_lsp/)
  cancellation.dispose()
})

test('the tree retains instance identities, crossing sites, reset details and unknown latency', () => {
  const reg = {
    id: 'Top.unit.q', name: 'q', kind: 'register', instance: 'Top.unit', source, width: 8,
    clocks: ['Top.clk'], reset: { signal: 'Top.rst', mode: 'async', polarity: 'active_low' },
    latency: { cycles: null, reason: 'feedback' }, drivers: [
      { signal: 'Top.x', source, kind: 'next', role: 'data' },
      { signal: 'Top.en', source, kind: 'next', role: 'guard' }
    ], consumers: []
  }
  const data = {
    selected: reg.id, signals: [reg], truncated: true,
    hierarchy: [
      { id: 'Top', parent: null, kind: 'module', module: 'Top', parameters: {} },
      { id: 'Top.unit', parent: 'Top', kind: 'module', module: 'Gate', parameters: { W: 8 } }
    ],
    paths: [{ direction: 'upstream', signals: [reg.id, 'Top.x'], locations: [source, null], stop: 'depth_limit' }],
    cdc_edges: [{ from: 'Top.x', to: reg.id, destination_clock: 'Top.clk', kind: 'synchronizer', source }]
  }
  const [hierarchy] = hardwareTree('hierarchy', data)
  const [unit] = hierarchy.children
  assert.equal(unit.description, 'Gate<W=8>')
  assert.equal(unit.children[0].children[0].signal, reg.id)
  const [domain] = hardwareTree('domains', data)
  assert.equal(domain.label, 'Top.clk')
  assert.equal(domain.children[0].location, source)
  const [crossing] = hardwareTree('cdc', data)
  assert.equal(crossing.location, source)
  assert.match(crossing.description, /unknown → Top.clk/)
  const [focused] = hardwareTree('signal', data)
  assert.match(focused.description, /register · 8 bits/)
  assert.match(focused.children[0].label, /Unknown latency · feedback/)
  assert.match(focused.children.find(item => item.label === 'Reset').description, /Top.rst · async · active low/)
  assert.equal(focused.children.find(item => item.label === 'Drivers').children.length, 2)
  assert.deepEqual(navigationTargets(data, 'drivers'), [source])
  const [paths] = hardwareTree('paths', data)
  assert.ok(paths.children.some(item => item.icon === 'warning'))
  const [path] = paths.children.find(item => item.label === 'Upstream').children
  assert.equal(path.children[0].location, source)
  assert.equal(path.children[1].signal, 'Top.x')
})

test('real stdio queries navigate an unsaved overlay and reject stale edits', { timeout: 15000 }, async t => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'syl editor ')))
  t.after(() => fs.rmSync(root, { recursive: true, force: true }))
  const file = path.join(root, 'main.syl')
  fs.writeFileSync(file, 'cell Saved(a: in Bit) -> b: Bit { b := a }\n')
  const uri = pathToFileURL(file).toString()
  const client = await server(t, pathToFileURL(root).toString())
  assert.deepEqual(client.initializeResult.capabilities.experimental.sylInspect, capability)
  const text = 'cell Top(clk: in Clock, d: in Bit) -> q: Bit {\n  log("💡") signal state: Bit := d\n  q := state\n}'
  const textDocument = { uri, version: 1 }
  assert.deepEqual(await client.change('didOpen', { ...textDocument, languageId: 'syl', text }), [])
  const params = { textDocument, position: { line: 2, character: 8 } }
  const result = await inspect(client, params, assert.fail, CancellationToken.None)
  assert.equal(result.top, 'Top')
  assert.equal(result.selected, 'Top.state')
  const [driver] = navigationTargets(result, 'drivers')
  assert.equal(driver.uri, uri)
  assert.equal(driver.range.start.line, 1)
  assert.equal(driver.range.start.character, Buffer.from(text).subarray(0, driver.byte_start).toString().split('\n').pop().length)
  assert.equal(navigationTargets(result, 'consumers')[0].range.start.line, 2)
  assert.equal(hardwareTree('signal', result)[0].signal, result.selected)
  const next = { uri, version: 2 }
  assert.deepEqual(await client.change('didChange', next, [{
    range: { start: { line: 2, character: 7 }, end: { line: 2, character: 12 } }, text: 'd'
  }]), [])
  await assert.rejects(inspect(client, params, assert.fail, CancellationToken.None), e => e.code === -32801)
  const latest = await inspect(client, { textDocument: next, signal: 'Top.q' }, assert.fail, CancellationToken.None)
  assert.equal(latest.signals[0].drivers[0].signal, 'Top.d')
})

test('SerialLogger references resolve clocked state and an imported FIFO through stdio', { timeout: 15000 }, async t => {
  const root = fs.realpathSync(path.resolve(__dirname, '../../../examples/soc'))
  const file = path.join(root, 'serial_logger.syl')
  const uri = pathToFileURL(file).href
  const text = fs.readFileSync(file, 'utf8')
  const client = await server(t, pathToFileURL(root).href)
  const textDocument = { uri, version: 1 }
  assert.deepEqual(await client.change('didOpen', { ...textDocument, languageId: 'syl', text }), [])
  const lines = text.split('\n')
  const line = lines.findIndex(row => row.includes('log_index := index'))
  const position = { line, character: lines[line].lastIndexOf('index') }
  const params = { textDocument, position, top: 'SerialLogger' }
  const data = await inspect(client, params, assert.fail, CancellationToken.None)
  const [signal] = hardwareTree('signal', data)
  assert.equal(signal.label, 'SerialLogger.index')
  assert.match(signal.description, /register · 4 bits/)
  assert.match(signal.tooltip, /SerialLogger\.clk/)
  assert.match(signal.tooltip, /Unknown latency · feedback/)
  const uses = navigationTargets(data, 'consumers')
  assert.ok(uses.some(site => site.uri === uri && site.range.start.line === line))
  const queue = data.hierarchy.find(instance => instance.id === 'SerialLogger.queue')
  assert.equal(queue.source.uri, uri)
  assert.equal(queue.canonical_path, 'std.fifo.StreamSyncFifo')
  assert.match(queue.definition.uri, /\/fifo\.syl$/)
  assert.equal(queue.parameters.DEPTH, '6')
})

test('dependency lock errors persist until every affected manifest is cleared by Syl', () => {
  const current = new Set()
  const diagnostics = new Map()
  const first = 'file:///project/syl.toml'
  const second = 'file:///dependency/syl.toml'
  const update = (...uris) => updateLockErrors(current, uris, diagnostics)
  diagnostics.set(first, [{ code: 'E_DEPENDENCY_LOCK' }])
  assert.equal(update(first), true)
  diagnostics.set(second, [{ code: { value: 'E_DEPENDENCY_LOCK' } }])
  assert.equal(update(second), false)
  diagnostics.set(first, [])
  assert.equal(update(first, 'file:///project/app.syl'), false)
  assert.deepEqual([...current], [second])
  diagnostics.set(second, [{ code: 'E_UNRELATED' }])
  assert.equal(update(second), true)
  assert.equal(current.size, 0)
  assert.equal(update(first), false)
})

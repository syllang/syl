'use strict'

const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { pathToFileURL } = require('node:url')
const test = require('node:test')
const { CancellationToken, CancellationTokenSource } = require('vscode-jsonrpc/node')
const { inspect } = require('../hardware/request')
const { hardwareTree, allNavigationTargets } = require('../hardware/model')
const { server: stdioServer } = require('./server-test')

const token = CancellationToken.None
const base = {
  textDocument: { uri: 'file:///wide.syl', version: 5 },
  position: { line: 8, character: 12 },
  parameters: { N: '1024', Active: true }, maxPaths: 2, maxDepth: 6
}

function client(send, maxPageSize = 2) {
  const method = 'syl/inspect'
  const experimental = {
    sylInspect: { method, version: 1 },
    sylInspectFocus: { method, version: 2, maxPageSize }
  }
  return {
    initializeResult: { capabilities: { experimental } },
    async sendRequest(name, params, cancel) {
      assert.equal(name, method)
      return send(params, cancel)
    }
  }
}

function site(line) {
  const start = { line, character: 1 }
  return {
    kind: 'assign', role: 'data', signal: 'Top.x' + line,
    source: { uri: base.textDocument.uri, range: { start, end: { line, character: 2 } } }
  }
}

function reply(offset = 0, id = 'Top.q') {
  const drivers = [site(1), site(2), site(1)]
  const consumers = [site(3), site(3), site(4), site(5)]
  const all = [...drivers, ...consumers].slice(offset, offset + 2)
  const pivot = Math.max(0, drivers.length - offset)
  return {
    kind: 'inspection',
    inspection: {
      schema_version: 2, top: 'Top', selected: id,
      hierarchy_total: 1, hierarchy: [{ id: 'Top', parent: null, module: 'Top', kind: 'module', parameters: {} }],
      cdc_edges_total: 0, cdc_edges: [], paths: [], truncated: true,
      page: { snapshot: 'rev', offset, total: 7, next: offset < 5 ? 'edges-' + (offset + 2) : null,
        drivers: drivers.length, consumers: consumers.length },
      signals: [{
        id, kind: 'register', instance: 'Top', width: 1, clocks: [], latency: { cycles: 1 },
        drivers: all.slice(0, pivot), consumers: all.slice(pivot)
      }]
    }
  }
}

function candidates(offset) {
  return {
    kind: 'chooseSignal', candidates: ['Top.a', 'Top.b', 'Top.c'].slice(offset, offset + 2),
    page: { snapshot: 'rev', offset, total: 3, next: !offset ? 'instances-2' : null }
  }
}

test('a paged picker keeps the top, parameters and bounds and discards the candidate cursor on selection', async () => {
  const requests = []
  const replies = [
    { kind: 'chooseTop', candidates: ['a.Top', 'b.Top'] },
    candidates(0), candidates(2), candidates(0), candidates(2), reply(0, 'Top.c'), reply(2, 'Top.c')
  ]
  const server = client(request => {
    requests.push({ ...request })
    return replies.shift()
  })
  const actions = ['b.Top', 'Next', 'Previous', 'Next', 'Top.c']
  const choose = (items, options, cancel) => {
    assert.equal(cancel, token)
    const action = actions.shift()
    if (action === 'b.Top') return items[1]
    assert.match(options.title, action === 'Next' ? /1–2 of 3/ : /3–3 of 3/)
    const selection = items.find(item => item.label.includes(action))
    assert.ok(selection)
    if (selection.link) assert.equal(selection.alwaysShow, true)
    return selection
  }
  const first = await inspect(server, base, choose, token)
  assert.equal(first.selected, 'Top.c')
  const direct = { ...base, top: 'b.Top', signal: first.selected }
  delete direct.position
  const second = await inspect(server, direct, assert.fail, token, first.pages.next)
  assert.equal(second.page.offset, 2)
  const start = { ...base, focus: true, pageSize: 2 }
  const initial = { ...start, top: 'b.Top' }
  const more = { ...initial, cursor: 'instances-2' }
  const picked = { ...direct, focus: true, pageSize: 2 }
  assert.deepEqual(requests, [start, initial, more, initial, more, picked, { ...picked, cursor: 'edges-2' }])
  assert.equal(base.signal, undefined)
})

test('next and previous tree controls keep exact edge ranges separate from truncated paths', async () => {
  const calls = []
  const server = client(request => {
    calls.push({ ...request })
    return reply(request.cursor ? Number(request.cursor.slice(6)) : 0)
  })
  const load = link => inspect(server, base, assert.fail, token, link)
  const groups = page => hardwareTree('signal', page)[0].children
  const description = (page, label) => groups(page).find(node => node.label === label).description
  const start = await load()
  assert.equal(description(start, 'Drivers'), '1–2 of 3')
  assert.equal(description(start, 'Consumers'), '0 of 4')
  assert.equal(description(start, 'Next connections'), 'Showing 1–2 of 7')
  assert.ok(groups(start).some(node => node.label === 'Path search truncated'))
  assert.ok(!hardwareTree('paths', start)[0].children.some(node => node.page))
  const mid = await load(start.pages.next)
  assert.equal(description(mid, 'Drivers'), '3–3 of 3')
  assert.equal(description(mid, 'Consumers'), '1–1 of 4')
  assert.deepEqual(groups(mid).filter(node => node.page).map(node => node.page), ['previous', 'next'])
  const back = await load(mid.pages.previous)
  assert.equal(back.page.offset, 0)
  assert.deepEqual(calls[0], calls[2])
  const later = await load((await load(back.pages.next)).pages.next)
  const end = await load(later.pages.next)
  assert.equal(description(end, 'Consumers'), '4–4 of 4')
  assert.equal(end.pages.next, undefined)
  assert.equal((await load(end.pages.previous)).page.offset, 4)
})

test('navigation deduplicates source sites across pages and stops when the requested role is complete', async () => {
  for (const [mode, expected, offsets] of [
    ['drivers', [1, 2], [0, 2]],
    ['consumers', [3, 4, 5], [0, 2, 4, 6]]
  ]) {
    const calls = []
    const server = client(request => {
      const offset = request.cursor ? Number(request.cursor.slice(6)) : 0
      calls.push(offset)
      return reply(offset)
    })
    const load = link => inspect(server, base, assert.fail, token, link)
    const targets = await allNavigationTargets(await load(), mode, load)
    assert.deepEqual(targets.map(location => location.range.start.line), expected)
    assert.deepEqual(calls, offsets)
  }
})

test('cursors require the same document version, snapshot, offset, stream and identity', async () => {
  const initial = await inspect(client(() => reply()), base, assert.fail, token)
  const cursor = initial.pages.next
  const stale = error => error.code === -32801
  const modified = { ...base, textDocument: { ...base.textDocument, version: 6 } }
  await assert.rejects(inspect(client(assert.fail), modified, assert.fail, token, cursor), stale)
  for (const change of [
    data => { data.page.snapshot = 'rev2' },
    data => { data.top = 'Other' },
    data => { data.selected = data.signals[0].id = 'Other.q' }
  ]) {
    const next = reply(2)
    change(next.inspection)
    await assert.rejects(inspect(client(() => next), base, assert.fail, token, cursor), stale)
  }
  await assert.rejects(inspect(client(() => candidates(2)), base, assert.fail, token, cursor), stale)
  const next = await inspect(client(() => reply(2)), base, assert.fail, token, cursor)
  const newer = reply()
  newer.inspection.page.snapshot = 'rev2'
  await assert.rejects(inspect(client(() => newer), base, assert.fail, token, next.pages.previous), stale)
})

test('reject malformed page boundaries, repeated cursors and inconsistent role counts', async () => {
  const initial = await inspect(client(() => reply()), base, assert.fail, token)
  for (const change of [
    data => { delete data.page },
    data => { data.page.offset = 0 },
    data => { data.page.next = null },
    data => { data.page.next = 'edges-2' },
    data => { data.page.drivers++ },
    data => { data.page.snapshot = '' },
    data => { data.signals[0].drivers = [] },
    data => { data.signals[0].consumers.push(site(8)) }
  ]) {
    const next = reply(2)
    change(next.inspection)
    await assert.rejects(inspect(client(() => next), base, assert.fail, token, initial.pages.next),
      /Unexpected hardware response/)
  }
})

test('a stale or cancelled picker never submits a follow-up signal query', async () => {
  for (const cancel of [true, false]) {
    const cancellation = new CancellationTokenSource()
    let requests = 0
    const server = client((request, requestedToken) => {
      assert.equal(requestedToken, cancellation.token)
      ++requests
      if (!request.cursor) return candidates(0)
      assert.equal(request.cursor, 'instances-2')
      if (cancel) cancellation.cancel()
      return { ...candidates(2), page: { ...candidates(2).page, snapshot: 'rev2' } }
    })
    const result = inspect(server, base, items => items.at(-1), cancellation.token)
    if (cancel) assert.equal(await result, undefined)
    else await assert.rejects(result, error => error.code === -32801)
    assert.equal(requests, 2)
    cancellation.dispose()
  }
})

test('cancelling a continuation never yields partial navigation locations', async () => {
  const cancellation = new CancellationTokenSource()
  const server = client(request => {
    if (!request.cursor) return reply()
    cancellation.cancel()
    return reply(2)
  })
  const load = link => inspect(server, base, assert.fail, cancellation.token, link)
  const result = await allNavigationTargets(await load(), 'drivers', load)
  assert.equal(result, undefined)
  cancellation.dispose()
})

test('the paged capability only applies to focused queries and caps page size at 64', async () => {
  const server = client(request => {
    if (!request.position) {
      assert.equal(request.focus, undefined)
      assert.equal(request.pageSize, undefined)
      return { kind: 'inspection', inspection: { schema_version: 1 } }
    }
    assert.equal(request.pageSize, 64)
    return { kind: 'noSignal' }
  }, 256)
  assert.equal(await inspect(server, base, assert.fail, token), null)
  const global = await inspect(server, { textDocument: base.textDocument }, assert.fail, token)
  assert.equal(global.schema_version, 1)
})

test('the chosen instance must still belong to the snapshot shown in the picker', async () => {
  const server = client(request => {
    if (!request.signal) return candidates(0)
    const response = reply(0, request.signal)
    response.inspection.page.snapshot = 'rev2'
    return response
  })
  await assert.rejects(inspect(server, base, items => items[0], token), error => error.code === -32801)
})

test('real WideAluArray choices and clock consumers match all 1024 v1 entries', { timeout: 30000 }, async t => {
  const file = fs.realpathSync(path.resolve(__dirname, '../../../examples/benchmarks/wide_alu_array.syl'))
  const server = await stdioServer(t, pathToFileURL(path.dirname(file)).href)
  const text = fs.readFileSync(file, 'utf8')
  const textDocument = { uri: pathToFileURL(file).href, version: 1 }
  assert.deepEqual(await server.change('didOpen', { ...textDocument, languageId: 'syl', text }), [])
  const offer = server.initializeResult.capabilities.experimental.sylInspectFocus
  const paged = offer?.maxPageSize > 0
  const params = { textDocument, top: 'WideAluArray', parameters: { N: '1024' }, maxDepth: 32, maxPaths: 64 }
  const lines = text.split('\n')
  const line = lines.findIndex(row => row.includes('reg acc:'))
  const at = { ...params, position: { line, character: lines[line].indexOf('acc') } }
  const legacy = await server.sendRequest('syl/inspect', at)
  const seen = []
  const selected = await inspect(server, at, items => {
    if (!paged) {
      seen.push(...items)
      return items[0]
    }
    const signals = items.filter(item => item.signal)
    assert.ok(signals.length && signals.length <= 64)
    seen.push(...signals.map(item => item.signal))
    return items.find(item => item.label.includes('Next instances')) ?? signals[0]
  }, token)
  assert.equal(seen.length, 1024)
  assert.equal(new Set(seen).size, seen.length)
  assert.deepEqual(seen, legacy.candidates)
  assert.ok(seen.includes(selected.selected))
  const clock = { ...params, signal: 'WideAluArray.clk' }
  const full = (await server.sendRequest('syl/inspect', clock)).inspection
  const load = link => inspect(server, clock, assert.fail, token, link)
  const first = await load()
  let current = first
  const consumers = []
  do {
    if (paged) {
      assert.equal(current.page.total, 1024)
      assert.equal(current.page.offset, consumers.length)
      assert.equal(current.page.snapshot, first.page.snapshot)
      assert.ok(current.signals[0].consumers.length <= 64)
    }
    consumers.push(...current.signals[0].consumers)
    current = current.pages?.next && await load(current.pages.next)
  } while (current)
  assert.equal(consumers.length, 1024)
  assert.equal(new Set(consumers.map(edge => edge.signal)).size, 1024)
  assert.deepEqual(consumers, full.signals[0].consumers)

  const exact = { ...params, signal: 'WideAluArray.lanes[1].acc' }
  const focused = await inspect(server, exact, assert.fail, token)
  assert.equal(focused.selected, exact.signal)
  assert.equal(focused.schema_version, offer ? 2 : 1)
  if (offer) {
    assert.equal(focused.hierarchy_total, 1025)
    assert.equal(focused.hierarchy.length, 2)
    const small = await inspect(server, { ...exact, parameters: { N: '4' } }, assert.fail, token)
    const size = data => Buffer.byteLength(JSON.stringify(data))
    assert.ok(size(focused) < 16 * 1024)
    assert.ok(size(focused) - size(small) < 1024)
    const original = (await server.sendRequest('syl/inspect', exact)).inspection
    assert.deepEqual(focused.signals, original.signals)
    assert.deepEqual(focused.paths, original.paths)
  }
  if (paged) {
    assert.ok(first.pages.next)
    const other = { ...first.pages.next.request, maxDepth: 1 }
    await assert.rejects(server.sendRequest('syl/inspect', other), error => error.code === -32801)
    const revision = { ...textDocument, version: 2 }
    assert.deepEqual(await server.change('didChange', revision, [{ text: '// 💡\n' + text }]), [])
    await assert.rejects(load(first.pages.next), error => error.code === -32801)
  }
})

'use strict'

// Observe the actual language client and tree provider in a VS Code
// development host. Commands, source overlays and stdio run unmodified.
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const path = require('node:path')

async function waitFor(condition) {
  const end = Date.now() + 5000
  while (!condition()) {
    assert.ok(Date.now() < end, 'timed out waiting for the hardware command')
    await new Promise(resolve => setTimeout(resolve, 20))
  }
}

exports.run = async vscode => {
  const { LanguageClient } = require('vscode-languageclient/node')
  const { HardwareView } = require('../hardware/view')
  const command = (id, ...args) => vscode.commands.executeCommand(id, ...args)
  const responses = []
  const send = LanguageClient.prototype.sendRequest
  const show = HardwareView.prototype.show
  let view
  let capabilities
  LanguageClient.prototype.sendRequest = async function (method, ...args) {
    const request = method === 'syl/inspect' ? { ...args[0] } : undefined
    const result = await send.call(this, method, ...args)
    if (method === 'syl/inspect') {
      capabilities = this.initializeResult.capabilities.experimental
      responses.push({ request, result })
    }
    return result
  }
  HardwareView.prototype.show = function (...args) {
    view = this
    return show.apply(this, args)
  }
  try {
    const content = [
      'cell Gate(d: in Bit) -> q: Bit { q := d }',
      'cell Top(x: in Bit) -> y: Bit {',
      '    let left = place Gate(d: x)',
      '    let right = place Gate(d: x)',
      '    y := left and right',
      '}'
    ].join('\n')
    const doc = await vscode.workspace.openTextDocument({ language: 'syl', content })
    const editor = await vscode.window.showTextDocument(doc)
    await command('vscode.executeDocumentSymbolProvider', doc.uri)
    await command('syl.showHierarchy')
    assert.equal(responses.at(-1).request.focus, undefined)
    assert.equal(responses.at(-1).result.inspection.schema_version, 1)
    const top = view.getChildren()[0]
    const right = view.getChildren(top).find(node => node.label === 'right')
    const input = view.getChildren(right).flatMap(node => view.getChildren(node))
      .find(node => node.signal === 'Top.right.d')
    assert.ok(input)
    await command('syl.inspectSignal', input)
    const { request, result } = responses.at(-1)
    assert.equal(request.signal, 'Top.right.d')
    assert.equal(request.position, undefined)
    const [selected] = view.getChildren()
    assert.equal(selected.signal, request.signal)
    if (capabilities.sylInspectFocus?.version === 2) {
      assert.equal(request.focus, true)
      assert.equal(result.inspection.schema_version, 2)
      const ancestry = view.getChildren(selected).find(node => node.label === 'Instance path')
      assert.equal(ancestry.description, '2 of 3 instances')
      assert.deepEqual(view.getChildren(ancestry).map(node => node.label), ['Top', 'Top.right'])
    } else {
      assert.equal(request.focus, undefined)
      assert.equal(result.inspection.schema_version, 1)
    }

    // A second command on the shared declaration must prompt. Moving the
    // cursor cancels that prompt without publishing a different selection.
    editor.selection = new vscode.Selection(0, 10, 0, 10)
    const pending = command('syl.inspectSignal')
    await waitFor(() => responses.at(-1).result.kind === 'chooseSignal')
    editor.selection = new vscode.Selection(1, 9, 1, 9)
    let finished = false
    pending.then(() => { finished = true })
    await waitFor(() => finished)
    assert.equal(view.roots[0], selected)
    assert.equal(responses.at(-1).result.kind, 'chooseSignal')

    // The old inline item cannot be used against a newer overlay. Refresh
    // re-inspects the exact right-hand instance at its new line.
    await editor.edit(edit => edit.insert(new vscode.Position(0, 0), '// 💡\n'))
    await waitFor(() => view.roots.length === 0)
    const before = responses.length
    await command('syl.inspectSignal', selected)
    assert.equal(responses.length, before)
    await command('syl.hardware.refresh')
    assert.equal(view.roots[0].signal, 'Top.right.d')
    assert.equal(view.roots[0].location.range.start.line, 1)
    assert.equal(responses.at(-1).request.textDocument.version, doc.version)
    for (const id of ['syl.showClockDomains', 'syl.showCdc']) {
      await command(id)
      assert.equal(responses.at(-1).request.focus, undefined)
      assert.equal(responses.at(-1).result.inspection.schema_version, 1)
    }
    await wideArray(vscode, command, view, responses, capabilities.sylInspectFocus?.maxPageSize)
    console.log('Syl hardware host verified protocol', result.inspection.schema_version)
  } finally {
    HardwareView.prototype.show = show
    LanguageClient.prototype.sendRequest = send
    await command('syl.hardware.close')
  }
}

async function wideArray(vscode, command, view, responses, limit) {
  const lanes = 1024
  const pageSize = limit ? Math.min(limit, 64) : lanes
  const expectedPages = Math.ceil(lanes / pageSize)
  const file = path.resolve(__dirname, '../../../examples/benchmarks/wide_alu_array.syl')
  const content = (await fs.readFile(file, 'utf8')).replace('N: nat = 4', 'N: nat = ' + lanes)
  const doc = await vscode.workspace.openTextDocument({ language: 'syl', content })
  const editor = await vscode.window.showTextDocument(doc)
  await command('vscode.executeDocumentSymbolProvider', doc.uri)
  const select = (needle, delta) => {
    const point = doc.positionAt(doc.getText().lastIndexOf(needle) + delta)
    editor.selection = new vscode.Selection(point, point)
  }
  const rows = () => view.getChildren(view.getChildren()[0])
  const turn = async node => {
    const item = view.getTreeItem(node)
    assert.equal(item.command.command, 'syl.hardware.page')
    await command(item.command.command, ...item.command.arguments)
  }

  select('clk: in Clock', 1)
  await command('syl.inspectSignal')
  assert.equal(view.roots[0].signal, 'WideAluArray.clk')
  const labels = []
  let oldNext
  for (;;) {
    const consumers = rows().find(row => row.label === 'Consumers')
    const entries = view.getChildren(consumers)
    assert.ok(entries.length && entries.length <= pageSize)
    labels.push(...entries.map(entry => entry.signal))
    const next = rows().find(row => row.page === 'next')
    if (!next) break
    assert.ok(labels.length < lanes)
    oldNext = next
    await turn(next)
  }
  assert.equal(labels.length, lanes)
  assert.equal(new Set(labels).size, lanes)
  if (limit) {
    assert.ok(oldNext)
    const count = responses.length
    await turn(oldNext)
    assert.equal(responses.length, count, 'discarded page buttons must have no effect')
    await turn(rows().find(row => row.page === 'previous'))
    assert.equal(responses.at(-1).result.inspection.page.offset, (expectedPages - 2) * pageSize)
    const staleButton = rows().find(row => row.page === 'next')
    await editor.edit(edit => edit.insert(new vscode.Position(0, 0), '// 💡\n'))
    await waitFor(() => view.roots.length === 0)
    await turn(staleButton)
    assert.equal(responses.length, count + 1, 'edits retire outstanding page controls')
    await command('syl.hardware.refresh')
    assert.equal(responses.at(-1).result.inspection.page.offset, 0)
    assert.equal(responses.at(-1).request.cursor, undefined)
  }

  // All clock consumers share one placement span. Peek should collapse
  // those locations into a single direct jump only after reading every page.
  select('clk: in Clock', 1)
  const before = responses.length
  await command('syl.findConsumers')
  assert.equal(responses.length - before, expectedPages)
  assert.match(doc.getText(editor.selection), /place WideAluPE/)

  select('reg acc:', 4)
  const selecting = command('syl.inspectSignal')
  await waitFor(() => responses.at(-1).result.kind === 'chooseSignal')
  const candidates = []
  for (;;) {
    const current = responses.at(-1)
    const { result } = current
    assert.equal(result.kind, 'chooseSignal')
    assert.ok(result.candidates.length && result.candidates.length <= pageSize)
    candidates.push(...result.candidates)
    assert.ok(candidates.length <= lanes)
    // Wait for the picker to render, then wrap from its first to last item.
    // The last item is Next on paged lists and the last signal on v1.
    await new Promise(resolve => setTimeout(resolve, 200))
    if (!limit || result.page.next) await command('workbench.action.quickOpenSelectPrevious')
    await command('workbench.action.acceptSelectedQuickOpenItem')
    await waitFor(() => responses.at(-1) !== current)
    if (!limit || !result.page.next) break
    assert.equal(responses.at(-1).request.cursor, result.page.next)
  }
  assert.equal(candidates.length, lanes)
  assert.equal(new Set(candidates).size, lanes)
  assert.equal(responses.at(-1).result.kind, 'inspection')
  await selecting
  const choice = responses.at(-2).result.candidates.at(limit ? 0 : -1)
  assert.equal(view.roots[0].signal, choice)
  assert.equal(responses.at(-1).request.signal, choice)
  assert.equal(responses.at(-1).request.cursor, undefined)
  assert.equal(responses.at(-1).request.position, undefined)
  console.log('Syl hardware host verified', labels.length, 'consumers and', candidates.length,
    'candidates across', expectedPages, expectedPages === 1 ? 'page each' : 'pages each')
}

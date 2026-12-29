'use strict'

// Observe the actual language client and tree provider in a VS Code
// development host. Commands, source overlays and stdio run unmodified.
const assert = require('node:assert/strict')
const { LanguageClient } = require('vscode-languageclient/node')
const { HardwareView } = require('../hardware/view')

async function waitFor(condition) {
  const end = Date.now() + 5000
  while (!condition()) {
    assert.ok(Date.now() < end, 'timed out waiting for the hardware command')
    await new Promise(resolve => setTimeout(resolve, 20))
  }
}

exports.run = async vscode => {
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
    console.log('Syl hardware host verified protocol', result.inspection.schema_version)
  } finally {
    HardwareView.prototype.show = show
    LanguageClient.prototype.sendRequest = send
    await command('syl.hardware.close')
  }
}

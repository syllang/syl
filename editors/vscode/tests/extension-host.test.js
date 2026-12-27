'use strict'

// Run in a VS Code development host with --extensionTestsPath=<this file>.
const assert = require('node:assert/strict')

exports.run = async () => {
  const vscode = require('vscode')
  const extension = vscode.extensions.getExtension('syllang.syl')
  await extension.activate()
  const commands = new Set(await vscode.commands.getCommands(true))
  for (const { command } of extension.packageJSON.contributes.commands) {
    assert.ok(commands.has(command), command)
  }

  const text = 'cell Top(d: in Bit) -> q: Bit {\n  signal state: Bit := d\n  q := state\n}'
  const document = await vscode.workspace.openTextDocument({ language: 'syl', content: text })
  const editor = await vscode.window.showTextDocument(document)
  const select = word => {
    const point = document.positionAt(document.getText().indexOf(word))
    editor.selection = new vscode.Selection(point, point)
  }
  await vscode.commands.executeCommand('vscode.executeDocumentSymbolProvider', document.uri)
  select('q:')
  await vscode.commands.executeCommand('syl.goToDriver')
  assert.equal(editor.selection.start.line, 2, 'go to the driver of q')

  await editor.edit(edit => edit.insert(new vscode.Position(1, 0), '  // unsaved 💡\n'))
  select('d:')
  await vscode.commands.executeCommand('syl.findConsumers')
  assert.equal(editor.selection.start.line, 2, 'visit the only use of d in the unsaved overlay')
  select('state:')
  for (const name of ['inspectSignal', 'showSignalPaths', 'showClockDomains', 'showCdc', 'showHierarchy']) {
    await vscode.commands.executeCommand('syl.' + name)
  }
  await vscode.commands.executeCommand('syl.hardware.refresh')
  await vscode.commands.executeCommand('syl.hardware.close')
}

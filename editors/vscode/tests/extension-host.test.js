'use strict'

// Run in a VS Code development host with --extensionTestsPath=<this file>.
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const os = require('node:os')
const path = require('node:path')
const { createHash } = require('node:crypto')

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
  editor.selection = new vscode.Selection(2, 7, 2, 12)
  assert.equal(document.getText(editor.selection), 'state')
  await vscode.commands.executeCommand('syl.goToDriver')
  assert.equal(editor.selection.start.line, 1, 'navigate from a selected reference')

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
  await mappedFiles(vscode)
  await require('./hardware-host.test').run(vscode)
}

async function mappedFiles(vscode) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'syl editor '))
  try {
    const source = vscode.Uri.file(path.join(root, 'gate.syl'))
    const generated = vscode.Uri.file(path.join(root, 'gate.sv'))
    const map = vscode.Uri.file(path.join(root, 'gate.json'))
    const syl = 'cell Gate() {}\n'
    const sv = 'module Gate(); endmodule\n'
    const digest = value => createHash('sha256').update(value).digest('hex')
    const location = (uri, start) => ({
      uri: uri.toString(),
      range: { start: { line: 0, character: start }, end: { line: 0, character: start + 4 } }
    })
    await fs.writeFile(source.fsPath, syl)
    await fs.writeFile(generated.fsPath, sv)
    const data = {
      kind: 'syl.sourceMap', schema_version: 1, top: 'Gate',
      sources: [{ uri: source.toString(), sha256: digest(syl) }],
      modules: [{
        name: 'Gate', file: generated.fsPath, canonical_path: ['Gate'], sha256: digest(sv),
        symbols: [{
          name: 'Gate', kind: 'module', scope: [], expansion_stack: [],
          source: location(source, 5), generated: location(generated, 7)
        }]
      }]
    }
    await fs.writeFile(map.fsPath, JSON.stringify(data))
    await vscode.commands.executeCommand('syl.openHardwareReport', map)
    const editor = await vscode.window.showTextDocument(source)
    editor.selection = new vscode.Selection(0, 5, 0, 5)
    await vscode.commands.executeCommand('syl.goToMappedSource')
    const rtl = vscode.window.activeTextEditor
    assert.equal(rtl.document.uri.toString(), generated.toString())
    assert.equal(rtl.document.getText(rtl.selection), 'Gate')
    await vscode.commands.executeCommand('syl.goToMappedSource')
    assert.equal(vscode.window.activeTextEditor.document.uri.toString(), source.toString())

    await dirtyRtlAlias(vscode, source, generated, root)
    const embedded = 'syl-std:///' + digest(syl) + '/logic.syl'
    data.sources = [{ uri: embedded, sha256: digest(syl), embedded_text: syl }]
    data.modules[0].symbols[0].source.uri = embedded
    await fs.writeFile(map.fsPath, JSON.stringify(data))
    await vscode.commands.executeCommand('syl.hardware.refresh')
    const generatedEditor = await vscode.window.showTextDocument(generated)
    generatedEditor.selection = new vscode.Selection(0, 7, 0, 7)
    await vscode.commands.executeCommand('syl.goToMappedSource')
    const library = vscode.window.activeTextEditor
    assert.equal(library.document.uri.scheme, 'syl-std')
    assert.equal(library.document.getText(), syl)
    await vscode.commands.executeCommand('syl.goToMappedSource')
    assert.equal(vscode.window.activeTextEditor.document.uri.toString(), generated.toString())
    await vscode.commands.executeCommand('syl.hardware.close')
  } finally {
    await fs.rm(root, { recursive: true, force: true })
  }
}

async function dirtyRtlAlias(vscode, source, generated, root) {
  const link = vscode.Uri.file(path.join(root, 'alias.sv'))
  try {
    await fs.symlink(generated.fsPath, link.fsPath)
  } catch (error) {
    if (['EPERM', 'ENOTSUP', 'EACCES'].includes(error.code)) return
    throw error
  }
  const rtl = await vscode.window.showTextDocument(link, { preview: false })
  await rtl.edit(edit => edit.insert(new vscode.Position(0, 0), '// dirty alias\n'))
  const current = await vscode.window.showTextDocument(source)
  current.selection = new vscode.Selection(0, 5, 0, 5)
  await vscode.commands.executeCommand('syl.goToMappedSource')
  assert.equal(vscode.window.activeTextEditor.document.uri.toString(), source.toString(),
    'an edited RTL alias must prevent a jump to the stale on-disk version')
  const restored = await vscode.window.showTextDocument(link)
  await vscode.commands.executeCommand('undo')
  restored.selection = new vscode.Selection(0, 7, 0, 7)
  await vscode.commands.executeCommand('syl.goToMappedSource')
  assert.equal(vscode.window.activeTextEditor.document.uri.toString(), source.toString(),
    'a restored RTL alias can navigate back to the mapped Syl source')
}

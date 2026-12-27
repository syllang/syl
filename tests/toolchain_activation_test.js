'use strict'

// Loaded by an isolated VS Code extension host after installing the built VSIX.
const assert = require('node:assert/strict')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const vscode = require('vscode')

exports.run = async function () {
  const extension = vscode.extensions.getExtension('syllang.syl')
  assert.ok(extension, 'VSIX was not installed')
  assert.equal(path.dirname(extension.extensionPath), process.env.SYL_TEST_EXTENSIONS)
  assert.equal(extension.packageJSON.version, process.env.SYL_TEST_VERSION)
  const project = vscode.workspace.workspaceFolders[0].uri
  const document = await vscode.workspace.openTextDocument(vscode.Uri.joinPath(project, 'increment.syl'))
  assert.equal(document.languageId, 'syl')
  await vscode.window.showTextDocument(document)
  // Let onLanguage activate the installed client. Do not call activate() ourselves.
  const deadline = Date.now() + 15000
  while (!extension.isActive && Date.now() < deadline) await delay(100)
  assert.ok(extension.isActive, 'opening a .syl document did not activate the VSIX')

  const position = document.positionAt(document.getText().lastIndexOf('word_increment'))
  const locations = await vscode.commands.executeCommand(
    'vscode.executeDefinitionProvider', document.uri, position
  )
  assert.equal(locations.length, 1, 'the installed language client did not resolve std.logic')
  const target = locations[0].targetUri || locations[0].uri
  assert.equal(path.basename(target.fsPath), 'logic.syl')
  assert.ok(path.dirname(target.fsPath).startsWith(path.join(process.env.TMPDIR, 'syl-std-')))
  console.log('Installed Syl VSIX activated and resolved ' + target.fsPath)
}

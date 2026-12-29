'use strict'

// Run in an empty VS Code development-host workspace. Only the two human
// decisions are scripted. Use the real language client, diff, compiler,
// text editor version checks and undo stack.
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const path = require('node:path')
const vscode = require('vscode')
const edits = require('../edits')

const source = '// 💡 → café\r\ncell Top(x: in Bit, y: out Bit) {\r\n    y := not x\r\n    y := not x\r\n}\r\n'
const expected = source.replace('    y := not x\r\n', '')

async function until(read, description) {
  for (let attempt = 0; attempt < 150; attempt++) {
    const result = await read()
    if (result) return result
    await new Promise(resolve => setTimeout(resolve, 80))
  }
  throw new Error('Timed out waiting for ' + description)
}

async function quickFix(document) {
  const issue = await until(() => vscode.languages.getDiagnostics(document.uri).find(d =>
    (d.code?.value ?? d.code) === 'E_MIDDLE_DUPLICATE_HARDWARE_DRIVER'), 'the compiler diagnostic')
  const actions = await vscode.commands.executeCommand(
    'vscode.executeCodeActionProvider', document.uri, issue.range, 'quickfix')
  const action = actions.find(item => item.command?.command === 'syl.previewVerifiedEdit')
  assert.ok(action, JSON.stringify(actions))
  assert.equal(action.edit, undefined)
  assert.equal(action.command.arguments[0].document_version, document.version)
  return action.command
}

exports.run = async () => {
  const root = vscode.workspace.workspaceFolders[0].uri.fsPath
  const file = path.join(root, 'top.syl')
  const plan = path.join(root, 'plan.json')
  const manifest = path.join(root, 'syl.toml')
  const other = path.join(root, 'other.syl')
  assert.deepEqual(await fs.readdir(root), [], 'use an empty extension-host workspace')
  const created = []
  const write = async (name, value) => {
    await fs.writeFile(name, value, { flag: 'wx' })
    created.push(name)
  }
  await write(file, source)
  await write(manifest, "[paths]\nworkspace_roots = ['.']\n")
  const stimulus = y => JSON.stringify({
    schema_version: 1, top: 'Top', steps: [{ drive: { x: 0 }, expect: { y } }]
  })
  await write(plan, stimulus(0))
  const register = edits.registerEdits
  let previewCount = 0
  let approvalCount = 0
  let approve = async () => false
  edits.registerEdits = (context, server, onWatched) => register(context, server, onWatched, {
    async choosePlan() {
      const preview = await until(() => vscode.workspace.textDocuments.find(d =>
        d.uri.scheme === 'syl-edit'), 'a separate read-only preview')
      assert.equal(preview.getText(), expected)
      previewCount++
      return plan
    },
    async confirm(proof) {
      assert.equal(proof.replay, 'pass')
      assert.equal(proof.observations, 1)
      approvalCount++
      return approve()
    }
  })
  try {
    await vscode.extensions.getExtension('syllang.syl').activate()
    const document = await vscode.workspace.openTextDocument(file)
    const focus = () => vscode.window.showTextDocument(document, {
      viewColumn: vscode.ViewColumn.One, preview: false
    })
    await focus()
    let command = await quickFix(document)
    const run = async () => {
      await focus()
      return vscode.commands.executeCommand(command.command, ...command.arguments)
    }
    assert.equal(await run(), false, 'a failed simulation must refuse the deletion')
    assert.equal(previewCount, 1)
    assert.equal(approvalCount, 0)
    assert.equal(document.getText(), source)
    await fs.writeFile(plan, stimulus(1))
    assert.equal(await run(), false, 'declining confirmation preserves the buffer')
    assert.equal(approvalCount, 1)
    assert.equal(document.getText(), source)
    approve = async () => {
      await fs.writeFile(plan, stimulus(0))
      return true
    }
    assert.equal(await run(), false, 'a plan changed during approval cannot authorize the edit')
    assert.equal(approvalCount, 2)
    assert.equal(document.getText(), source)
    await fs.writeFile(plan, stimulus(1))
    approve = async () => true
    assert.equal(await run(), true)
    assert.equal(approvalCount, 3)
    assert.equal(document.getText(), expected)
    assert.equal(document.isDirty, true)
    assert.equal(await fs.readFile(file, 'utf8'), source)
    assert.equal(await run(), false, 'a stale command cannot run after a version change')
    assert.equal(document.getText(), expected)
    await focus()
    await vscode.commands.executeCommand('undo')
    assert.equal(document.getText(), source)
    assert.equal(await run(), false, 'same contents after undo have a new editor version')
    assert.equal(approvalCount, 3)
    command = await quickFix(document)
    approve = async () => {
      await write(other, 'cell Other() {}\n')
      return true
    }
    assert.equal(await run(), false, 'a workspace change during approval invalidates the candidate')
    assert.equal(approvalCount, 4)
    assert.equal(document.getText(), source)
    assert.equal(await fs.readFile(file, 'utf8'), source)
    console.log('Verified edit preview, failed simulation, cancellation, apply, staleness and undo passed.')
  } finally {
    edits.registerEdits = register
    await Promise.all(created.map(name => fs.rm(name, { force: true })))
  }
}

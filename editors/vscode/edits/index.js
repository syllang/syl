'use strict'

const vscode = require('vscode')
const { randomUUID } = require('node:crypto')
const { compilerPath } = require('./compiler')
const { changed, checkVersion } = require('./guard')
const { review } = require('./review')

const scheme = 'syl-edit'
const command = 'syl.previewVerifiedEdit'

async function choosePlan(folder) {
  const label = 'Choose test plan'
  const answer = await vscode.window.showInformationMessage(
    'Review the proposed Syl change in the diff. Verification runs on an isolated copy.', label)
  if (answer !== label) return
  const [file] = await vscode.window.showOpenDialog({
    title: 'Select a Syl test plan that checks the edited output',
    defaultUri: folder.uri, openLabel: 'Verify', filters: { 'Test plan': ['json'] },
    canSelectMany: false
  }) || []
  if (!file) return
  if (file.scheme !== 'file' || file.authority) throw new Error('Choose a local Syl test plan.')
  return file.fsPath
}

async function confirm(proof) {
  const label = 'Apply to buffer'
  const answer = await vscode.window.showInformationMessage(
    'Apply the verified deletion to the open Syl document?', {
      modal: true,
      detail: 'Recheck, simulation and replay passed for ' + proof.top + '. ' +
        'The plan checked the edited output ' + proof.observations +
        (proof.observations === 1 ? ' time.' : ' times.') + ' You can review the buffer before saving.'
    }, label)
  return answer === label
}

function editorSession(edit, server, signal) {
  const document = vscode.window.activeTextEditor?.document
  if (!vscode.workspace.isTrusted || document?.languageId !== 'syl' || document.uri.scheme !== 'file' ||
      document.uri.authority || !edit || typeof edit !== 'object') {
    throw new Error('Select the source file in a trusted local Syl workspace.')
  }
  const folder = vscode.workspace.getWorkspaceFolder(document.uri)
  if (!folder || folder.uri.scheme !== 'file' || folder.uri.authority) {
    throw new Error('Open the Syl project folder before verifying a change.')
  }
  if (vscode.workspace.textDocuments.some(d => d.isDirty && (
    d.languageId === 'syl' || /\.(?:lock|toml|json)$/i.test(d.uri.path)
  ))) throw new Error('Save the Syl project and test plan before requesting a preview.')
  return { edit, document, root: folder.uri.fsPath, folder, compiler: compilerPath(server), signal }
}

function registerEdits(context, server, onWatchedInput, interaction = { choosePlan, confirm }) {
  const contents = new Map()
  let pending
  const invalidate = () => pending?.abort()
  const watcher = vscode.workspace.createFileSystemWatcher('**/{*.syl,syl.toml,syl.lock}')
  const provider = vscode.workspace.registerTextDocumentContentProvider(scheme, {
    provideTextDocumentContent(uri) {
      const value = contents.get(uri.toString())
      if (value == null) throw new Error('This preview expired. Request another Syl quick fix.')
      return value
    }
  })
  const handler = vscode.commands.registerCommand(command, async edit => {
    invalidate()
    const controller = new AbortController()
    pending = controller
    try {
      const session = editorSession(edit, server, controller.signal)
      const { document, folder } = session
      const applied = await review(session, {
        async preview(text) {
          const uri = vscode.Uri.from({ scheme, path: '/' + randomUUID() + '/proposed.syl' })
          contents.set(uri.toString(), text)
          try {
            await vscode.commands.executeCommand('vscode.diff', document.uri, uri,
              'Syl · Remove duplicate drive to ' + edit.output,
              { viewColumn: vscode.ViewColumn.Beside, preview: true })
          } catch (error) {
            contents.delete(uri.toString())
            throw error
          }
        },
        choosePlan: () => interaction.choosePlan(folder),
        confirm: interaction.confirm,
        async focusSource() {
          const editor = await vscode.window.showTextDocument(document, { preview: false })
          return (start, end) => {
            checkVersion(session)
            if (editor.document !== document) throw changed()
            // TextEditor.edit includes the document version in the request.
            return editor.edit(builder => builder.delete(new vscode.Range(start, end)))
          }
        }
      })
      if (applied) vscode.window.showInformationMessage('Applied the verified Syl change to the editor.')
      return applied
    } catch (error) {
      const message = controller.signal.aborted ? changed().message : error.message
      vscode.window.showWarningMessage('Syl preview failed. ' + message)
      return false
    } finally {
      if (pending === controller) pending = undefined
    }
  })
  context.subscriptions.push(
    handler, provider, watcher,
    watcher.onDidCreate(invalidate), watcher.onDidChange(invalidate), watcher.onDidDelete(invalidate),
    onWatchedInput(invalidate),
    vscode.workspace.onDidChangeWorkspaceFolders(invalidate),
    vscode.workspace.onDidChangeTextDocument(({ document, contentChanges }) => {
      if (contentChanges.length && (document.uri.scheme === 'file' || document.languageId === 'syl')) invalidate()
    }),
    vscode.workspace.onDidCloseTextDocument(document => {
      if (document.uri.scheme === scheme) contents.delete(document.uri.toString())
      else if (document.languageId === 'syl') invalidate()
    }),
    { dispose() { invalidate(); contents.clear() } }
  )
}

module.exports = { registerEdits }

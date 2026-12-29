'use strict'

const vscode = require('vscode')
const { registerEdits } = require('./edits')
const { registerHardware } = require('./hardware')
const { LanguageClient, TransportKind } = require('vscode-languageclient/node')

let client

async function activate(context) {
  const command = vscode.workspace.getConfiguration('syl').get('lsp.path', 'syl_lsp')
  const watchedInputs = new vscode.EventEmitter()
  client = new LanguageClient(
    'syl', 'Syl Language Server',
    { command, transport: TransportKind.stdio },
    {
      initializationOptions: { syl: { verifiedEdits: 1 } },
      documentSelector: [{ language: 'syl', scheme: 'file' }, { language: 'syl', scheme: 'untitled' }],
      middleware: {
        workspace: {
          didChangeWatchedFile(event, next) {
            const sent = next(event)
            watchedInputs.fire(sent)
            return sent
          }
        }
      }
    }
  )
  context.subscriptions.push(client, watchedInputs)
  registerHardware(context, client, watchedInputs.event)
  registerEdits(context, command, watchedInputs.event)
  try {
    await client.start()
  } catch (error) {
    vscode.window.showErrorMessage(
      `Could not start ${command}. Install syl_lsp or set syl.lsp.path and reload the window. ${error.message}`
    )
  }
}

async function deactivate() {
  if (client?.isRunning()) await client.stop()
}

module.exports = { activate, deactivate }

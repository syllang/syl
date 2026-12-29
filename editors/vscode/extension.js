'use strict'

const vscode = require('vscode')
const { registerHardware } = require('./hardware')
const { LanguageClient, TransportKind } = require('vscode-languageclient/node')

let client

async function activate(context) {
  const command = vscode.workspace.getConfiguration('syl').get('lsp.path', 'syl_lsp')
  client = new LanguageClient(
    'syl', 'Syl Language Server',
    { command, transport: TransportKind.stdio },
    { documentSelector: [{ language: 'syl', scheme: 'file' }, { language: 'syl', scheme: 'untitled' }] }
  )
  context.subscriptions.push(client)
  registerHardware(context, client)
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

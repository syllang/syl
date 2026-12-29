'use strict'

const fs = require('node:fs')
const path = require('node:path')
const { spawn } = require('node:child_process')
const { once, EventEmitter } = require('node:events')
const { createMessageConnection } = require('vscode-jsonrpc/node')

async function server(t, rootUri) {
  const local = path.resolve(__dirname, '../../../target/debug/syl_lsp' + (process.platform === 'win32' ? '.exe' : ''))
  const command = process.env.SYL_LSP || (fs.existsSync(local) ? local : 'syl_lsp')
  const child = spawn(command, [], { stdio: ['pipe', 'pipe', 'inherit'] })
  await once(child, 'spawn')
  const rpc = createMessageConnection(child.stdout, child.stdin)
  t.after(() => {
    rpc.dispose()
    child.kill()
  })
  const diagnostics = new EventEmitter()
  rpc.onNotification('textDocument/publishDiagnostics', ({ uri, version, diagnostics: items }) => {
    diagnostics.emit(uri + '#' + version, items)
  })
  rpc.listen()
  const initializeResult = await rpc.sendRequest('initialize', { rootUri, capabilities: {} })
  await rpc.sendNotification('initialized', {})
  return {
    initializeResult,
    sendRequest: rpc.sendRequest.bind(rpc),
    async change(method, { uri, version, ...document }, contentChanges) {
      const published = once(diagnostics, uri + '#' + version)
      await rpc.sendNotification('textDocument/' + method, {
        textDocument: { uri, version, ...document }, contentChanges
      })
      return (await published)[0]
    }
  }
}

module.exports = { server }

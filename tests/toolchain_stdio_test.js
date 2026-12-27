'use strict'

const assert = require('node:assert/strict')
const { spawn } = require('node:child_process')
const { createHash } = require('node:crypto')
const { once } = require('node:events')
const fs = require('node:fs')
const { createRequire } = require('node:module')
const path = require('node:path')
const test = require('node:test')
const { fileURLToPath, pathToFileURL } = require('node:url')

const [extension, manifestFile, server] = process.argv.slice(2)
const manifest = JSON.parse(fs.readFileSync(manifestFile))

test('installed VSIX transports and server resolve the embedded standard library', { timeout: 20000 }, async t => {
  // Load the protocol implementation from the shipped extension, with no npm install.
  const client = createRequire(path.join(extension, 'package.json'))
  for (const dependency of ['vscode-languageclient/node', 'vscode-languageserver-protocol/node']) {
    assert.ok(client.resolve(dependency).startsWith(path.join(extension, 'node_modules') + path.sep))
  }
  const protocol = client('vscode-languageserver-protocol/node')
  const child = spawn(server, ['--stdio'], { stdio: ['pipe', 'pipe', 'inherit'] })
  const connection = protocol.createProtocolConnection(child.stdout, child.stdin)
  t.after(() => {
    connection.dispose()
    if (child.exitCode === null) child.kill()
  })
  connection.listen()
  const init = await connection.sendRequest('initialize', {
    processId: process.pid, rootUri: pathToFileURL(process.cwd()).href, capabilities: {}
  })
  assert.deepEqual(init.serverInfo, { name: 'syl_lsp', version: manifest.version })
  assert.equal(init.capabilities.definitionProvider, true)
  await connection.sendNotification('initialized', {})
  const file = path.resolve('increment.syl')
  const text = fs.readFileSync(file, 'utf8')
  const uri = pathToFileURL(file).href
  const opened = new Promise(resolve => {
    connection.onNotification('textDocument/publishDiagnostics', params => {
      if (params.uri === uri && params.version === 1) resolve(params.diagnostics)
    })
  })
  await connection.sendNotification('textDocument/didOpen', {
    textDocument: { uri, languageId: 'syl', version: 1, text }
  })
  assert.deepEqual(await opened, [])
  const lines = text.slice(0, text.lastIndexOf('word_increment')).split('\n')
  const definition = await connection.sendRequest('textDocument/definition', {
    textDocument: { uri }, position: { line: lines.length - 1, character: lines.at(-1).length }
  })
  const library = fileURLToPath(definition.uri)
  assert.equal(path.basename(library), 'logic.syl')
  const root = path.dirname(library)
  assert.ok(path.basename(root).startsWith('syl-std-'), root)
  assert.equal(fs.realpathSync(path.dirname(root)), fs.realpathSync(process.env.TMPDIR))
  const embedded = {}
  for (const name of fs.readdirSync(root, { recursive: true })) {
    if (!name.endsWith('.syl')) continue
    const source = fs.readFileSync(path.join(root, name))
    embedded[name.split(path.sep).join('/')] = createHash('sha256').update(source).digest('hex')
  }
  assert.deepEqual(embedded, manifest.embedded_std_sha256)

  await connection.sendRequest('shutdown')
  const exited = once(child, 'exit')
  await connection.sendNotification('exit')
  child.stdin.end()
  assert.deepEqual(await exited, [0, null])
})

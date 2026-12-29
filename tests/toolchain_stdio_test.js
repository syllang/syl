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

function position(text, fragment) {
  const offset = text.indexOf(fragment)
  assert.notEqual(offset, -1, fragment)
  const lines = text.slice(0, offset).split('\n')
  return { line: lines.length - 1, character: lines.at(-1).length }
}

async function navigation(load, client, token, uri, text) {
  const { inspect } = load('./hardware/request')
  const { navigationTargets } = load('./hardware/model')
  const { readReportFile } = load('./hardware/reportFile')
  const { mappedTargets, verifyContent } = load('./hardware/report')

  for (const [port, relation] of [['y', 'drivers'], ['x', 'consumers']]) {
    const params = { textDocument: { uri, version: 1 }, position: position(text, port + ':') }
    const data = await inspect(client, params, assert.fail, token)
    assert.equal(data.selected, 'Increment.' + port)
    const targets = navigationTargets(data, relation)
    assert.equal(targets.length, 1, relation)
    assert.equal(fileURLToPath(targets[0].uri), fileURLToPath(uri))
    assert.equal(targets[0].range.start.line, position(text, 'y :=').line)
  }

  const report = await readReportFile('increment.json', token)
  const [forward] = mappedTargets(report.mappings, uri, position(text, 'Increment('))
  assert.equal(fileURLToPath(forward.to.uri), path.resolve('increment.sv'))
  verifyContent(fs.readFileSync('increment.sv'), forward.to)
  const [reverse] = mappedTargets(report.mappings, forward.to.uri, forward.to.range.start)
  assert.deepEqual(reverse.to, forward.from)
  verifyContent(text, reverse.to)
}

test('installed VSIX follows std, signal and RTL links', { timeout: 20000 }, async t => {
  // Load the protocol implementation from the shipped extension, with no npm install.
  const load = createRequire(path.join(extension, 'package.json'))
  for (const dependency of ['vscode-languageclient/node', 'vscode-languageserver-protocol/node']) {
    assert.ok(load.resolve(dependency).startsWith(path.join(extension, 'node_modules') + path.sep))
  }
  const protocol = load('vscode-languageserver-protocol/node')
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
      // The language server may leave brackets literal where Node escapes them.
      if (params.version === 1 && params.uri.startsWith('file:') && fileURLToPath(params.uri) === file) {
        resolve(params.diagnostics)
      }
    })
  })
  await connection.sendNotification('textDocument/didOpen', {
    textDocument: { uri, languageId: 'syl', version: 1, text }
  })
  assert.deepEqual(await opened, [])
  const definition = await connection.sendRequest('textDocument/definition', {
    textDocument: { uri }, position: position(text, 'word_increment<')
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
  await navigation(load, {
    initializeResult: init, sendRequest: connection.sendRequest.bind(connection)
  }, protocol.CancellationToken.None, uri, text)

  await connection.sendRequest('shutdown')
  const exited = once(child, 'exit')
  await connection.sendNotification('exit')
  child.stdin.end()
  assert.deepEqual(await exited, [0, null])
})

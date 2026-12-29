'use strict'

const assert = require('node:assert/strict')
const test = require('node:test')
const fs = require('node:fs')
const path = require('node:path')
const { server } = require('./server-test')
const tm = require('vscode-textmate')
const onig = require('vscode-oniguruma')
const manifest = require('../package.json')

test('language registration, server command and configuration', () => {
  const language = manifest.contributes.languages[0]
  assert.equal(language.id, 'syl')
  assert.deepEqual(language.extensions, ['.syl'])
  const config = require(path.join(__dirname, '..', language.configuration))
  assert.equal(config.comments.lineComment, '//')
  assert.match('cell Top() {', new RegExp(config.indentationRules.increaseIndentPattern))
  assert.match('}', new RegExp(config.indentationRules.decreaseIndentPattern))
  assert.equal(manifest.contributes.configuration.properties['syl.lsp.path'].default, 'syl_lsp')
  assert.ok(fs.existsSync(path.join(__dirname, '..', manifest.main)))
})

test('TextMate tokenizes a complete Syl fragment including formatted captures', async () => {
  const wasm = fs.readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm'))
  await onig.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength))
  const grammar = manifest.contributes.grammars[0]
  const registry = new tm.Registry({
    onigLib: Promise.resolve(onig),
    loadGrammar: async () => require(path.join(__dirname, '..', grammar.path))
  })
  const syntax = await registry.loadGrammar(grammar.scopeName)
  const line = '@name cell Test(clk: in Clock) { mem a: [4] UInt<8> log("word={a[0]:#x}") } // ok'
  const tokens = syntax.tokenizeLine(line, tm.INITIAL).tokens
  for (const [value, scope] of Object.entries({
    '@name': 'storage.modifier.attribute', Test: 'entity.name.function', Clock: 'support.type',
    mem: 'storage.type', log: 'support.function', ':#x': 'constant.other.format', '// ok': 'comment.line'
  })) {
    assert.ok(tokens.some(t => line.slice(t.startIndex, t.endIndex) === value &&
      t.scopes.some(s => s.startsWith(scope))), value)
  }
  registry.dispose()
})

test('real language server negotiates editor capabilities over stdio', { timeout: 10000 }, async t => {
  const client = await server(t)
  const caps = client.initializeResult.capabilities
  assert.equal(caps.documentFormattingProvider, true)
  assert.deepEqual(caps.completionProvider.triggerCharacters, ['.', ':'])
  assert.equal(caps.renameProvider.prepareProvider, true)
})

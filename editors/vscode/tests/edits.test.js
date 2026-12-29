'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const os = require('node:os')
const path = require('node:path')
const { pathToFileURL } = require('node:url')
const { createHash } = require('node:crypto')
const { compilerPath } = require('../edits/compiler')
const { checkedEdit, planDigest } = require('../edits/guard')

const drive = '\ty := not x\r\n'
const source = '// 💡 café\r\ncell Top(x: in Bit, y: out Bit) {\r\n' + drive + drive + '}\r\n'
const edited = source.replace(drive, '')
const sha256 = content => createHash('sha256').update(content).digest('hex')

async function fixture(t) {
  const root = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), 'syl β ')))
  t.after(() => fs.rm(root, { recursive: true, force: true }))
  const file = path.join(root, 'top.syl')
  await fs.writeFile(file, source)
  const first = Buffer.from(source).lastIndexOf(drive)
  const document = {
    version: 7, uri: { fsPath: file }, getText: () => source,
    positionAt(offset) {
      const lines = source.slice(0, offset).split('\n')
      return { line: lines.length - 1, character: lines.at(-1).length }
    }
  }
  const edit = {
    schema_version: 1, kind: 'remove_duplicate_output_drive', code: 'E_MIDDLE_DUPLICATE_HARDWARE_DRIVER',
    requires: [
      'unchanged_document_version', 'unchanged_source_and_workspace', 'single_error',
      'adjacent_identical_output_drives', 'writable_unlinked_workspace_file',
      'clean_recheck', 'passing_plan_observing_output'
    ],
    document_version: 7, uri: pathToFileURL(file).toString(),
    source_sha256: sha256(source), edited_sha256: sha256(edited),
    expected_text: drive, new_text: '',
    remove: {
      byte_start: first, byte_end: first + Buffer.byteLength(drive),
      range: { start: { line: 3, character: 0 }, end: { line: 4, character: 0 } }
    }
  }
  return { root, document, edit, signal: new AbortController().signal }
}

test('editor preview checks UTF-8 bytes, UTF-16 ranges, file URI and both SHA-256 values', async t => {
  const session = await fixture(t)
  const { edit } = session
  assert.deepEqual(await checkedEdit(session), { text: edited, ...edit.remove.range })
  for (const replacement of [
    { uri: pathToFileURL(path.join(session.root, 'other.syl')).toString() },
    { source_sha256: sha256(edited) }, { edited_sha256: sha256(source) },
    { requires: [] }, { requires: [...edit.requires, 'future_condition'] },
    { new_text: '// injected' }, { expected_text: drive.replace('\r', '') },
    { remove: { ...edit.remove, byte_start: source.lastIndexOf(drive) } },
    { remove: { ...edit.remove, range: { ...edit.remove.range, end: { line: 3, character: 5 } } } }
  ]) {
    await assert.rejects(checkedEdit({ ...session, edit: { ...edit, ...replacement } }))
  }
  assert.equal(await fs.readFile(session.document.uri.fsPath, 'utf8'), source)
})

test('an old editor version, unsaved buffer, cancellation or stale disk invalidates a preview', async t => {
  const session = await fixture(t)
  const { document } = session
  for (const change of [{ version: 8 }, { isDirty: true }, { isClosed: true }]) {
    await assert.rejects(checkedEdit({ ...session, document: { ...document, ...change } }))
  }
  await assert.rejects(checkedEdit({ ...session, signal: AbortSignal.abort() }))
  await fs.writeFile(document.uri.fsPath, source.replace('café', 'cafe'))
  await assert.rejects(checkedEdit(session))
})

test('workspace boundary, package cache, read-only and alias checks precede any editor change', async t => {
  const session = await fixture(t)
  const { root, document } = session
  const file = document.uri.fsPath
  await assert.rejects(checkedEdit({ ...session, root: path.join(root, 'subdir') }))
  const cache = path.join(root, '.syl', 'deps')
  await fs.mkdir(cache, { recursive: true })
  const hidden = path.join(cache, 'plan.json')
  await fs.writeFile(hidden, '[]')
  await assert.rejects(planDigest(root, hidden))
  const plan = path.join(root, 'plan.json')
  await fs.writeFile(plan, '{"steps":[]}\r\n')
  assert.equal(await planDigest(root, plan), sha256('{"steps":[]}\r\n'))
  await fs.truncate(plan, 4 * 1024 * 1024 + 1)
  await assert.rejects(planDigest(root, plan))
  if (process.platform === 'win32') return
  await fs.chmod(file, 0o444)
  await assert.rejects(checkedEdit(session), /read-only/)
  await fs.chmod(file, 0o600)
  const alias = path.join(root, 'alias.syl')
  await fs.link(file, alias)
  await assert.rejects(checkedEdit(session), /without links/)
  await fs.unlink(file)
  await fs.symlink(alias, file)
  await assert.rejects(checkedEdit(session), /symbolic links/)
})

test('the compiler comes from the configured language-server installation', () => {
  const name = process.platform === 'win32' ? 'sylc.exe' : 'sylc'
  assert.equal(compilerPath('syl_lsp'), name)
  const folder = path.resolve('toolchain with spaces')
  assert.equal(compilerPath(path.join(folder, 'syl_lsp')), path.join(folder, name))
  assert.throws(() => compilerPath(path.join('untrusted', 'syl_lsp')), /absolute path/)
})
